//! Standalone functionality/extension to enable GPUI apps to only launch a single instance at a time,
//! such that secondary launches notify the original instance (e.g. to make a new window).
//!
//! You can enable logging for this module via the [`LOG`] target.
use crate::{Entity, context::AppContextEntity};
use std::{
    hash::{Hash, Hasher},
    path::PathBuf,
};

mod lock;

pub use lock::*;

/// The log target of the single-instance module.
pub const LOG: &'static str = "gpui::single_instance";

/// A reservation of the single-instance mechanic, as a result of establishing ownership over the lock.
/// Can be provided to [`SingleInstance::new`] to create the entity and hold ownership for the lifetime of the application.
pub struct Reservation {
    handle: InstanceLock,
    recv: async_channel::Receiver<Event>,
}

/// Representative ownership over the only instance of this application. It should be
/// stored somewhere that lives for the lifetime of the application (e.g. global entities).
/// When it is dropped, other instances of this application will be able to take ownership over the locking mechanism.
pub struct SingleInstance {
    /// The entire functionality hinges on only dropping struct when the application is shutting down (or at least once new instances are permitted).
    #[allow(dead_code)]
    handle: InstanceLock,
}

/// A secondary instance of this application has tried to launch. That instance was informed that it should not continue launching.
pub struct TriggeredBySecondaryInstance;
impl gpui::EventEmitter<TriggeredBySecondaryInstance> for SingleInstance {}

impl SingleInstance {
    /// Creates a path to the default location of the single-instance lock file, for a given unique application id.
    ///
    /// This `app_id` should be equivalent to a unique-identifier, e.g. `com.author.application`.
    pub fn lock_path(app_id: impl AsRef<str>) -> PathBuf {
        let hash = {
            let mut hasher = std::hash::DefaultHasher::new();
            app_id.as_ref().as_bytes().hash(&mut hasher);
            hasher.finish()
        };
        std::env::temp_dir().join(format!("{hash:016x}.lock"))
    }

    /// Attempts to establish a lock over the application, which is stored at the given `path`.
    /// This path should be a temporary system-internal file unique to the application.
    ///
    /// If None is returned, then this is NOT the primary reservation and the primary instance has been
    /// notified that a secondary instance has been triggered. Its recommended that this instance fail to launch / stop executing.
    ///
    /// If a [`Reservation`] is returned, it should be provided to [`SingleInstance::new`] during app initialization.
    pub fn reserve(path: PathBuf) -> Option<Reservation> {
        let mut out_handle = None::<InstanceLock>;
        let (send, recv) = async_channel::unbounded();
        let notify_activation = move |evt: Event| {
            let _ = send.try_send(evt);
        };
        log::info!(target: LOG, "acquiring lock {path:?}");
        match InstanceLock::acquire(path, notify_activation) {
            Ok(Response::PrimaryInstance(handle)) => {
                out_handle = Some(handle);
            }
            Ok(Response::SecondaryInstance) => {
                log::info!(target: LOG, "detected existing instance, sending activation trigger and stopping this instance");
                return None;
            }
            Ok(Response::FailedToContactPrimaryInstance(err)) => {
                log::error!(target: LOG, "failed to contact primary instance {err:?}")
            }
            Err(err) => log::error!(target: LOG, "failed to process startup {err:?}"),
        }
        out_handle.map(move |handle| Reservation { handle, recv })
    }

    /// Used to create an entity to store the successful reservation lock in.
    /// Its recommended that this entity is stored in global data, so it lives for the lifetime of the application.
    /// If a secondary instance is triggered, you can respond to the event by subscribing
    /// to [`TriggeredBySecondaryInstance`] on the resulting entity.
    pub fn new(Reservation { handle, recv }: Reservation, cx: &mut gpui::Context<Self>) -> Self {
        cx.spawn(async move |weak_this, cx| {
					while let Ok(evt) = recv.recv().await {
						match evt {
							Event::TriggeredBySecondaryInstance => {
								use gpui::context::AppContextEntity;
								log::debug!(target: LOG, "triggered by secondary instance launch");
								let Some(entity) = weak_this.upgrade() else { return };
								cx.emit(&entity, TriggeredBySecondaryInstance);
							}
							Event::ListenerStopped { lock_path, error } => {
								log::debug!(target: LOG, "listener forcibly stopped {lock_path:?} {error:?}");
								break;
							}
						}
					}
				})
				.detach();
        Self { handle }
    }

    /// Basic API to acquire a lock reservation and generate the entity.
    ///
    /// This `app_id` should be equivalent to a unique-identifier, e.g. `com.author.application`.
    ///
    /// If this returns None, the current application instance should not launch.
    /// Otherwise, the resulting entity should be stored for the lifetime of the application.
    ///
    /// Callers can listen for triggers by subscribing to the entity's [`TriggeredBySecondaryInstance`] event.
    pub fn acquire<T: AppContextEntity>(
        app_id: impl AsRef<str>,
        app: &mut T,
    ) -> Option<Entity<Self>> {
        let reservation = match Self::reserve(Self::lock_path(app_id)) {
            Some(reservation) => reservation,
            // secondary launch, should immediately close/stop this runtime
            None => return None,
        };
        Some(app.new(|cx| Self::new(reservation, cx)))
    }
}
