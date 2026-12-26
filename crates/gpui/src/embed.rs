//! Helpers for working with [embedded rust](rust_embed::RustEmbed) assets and fonts
use crate::{AssetEntry, SharedString};
use std::borrow::Cow;

/// Macro which constructs a match statement to convert rust_embed string-literal asset paths to some application-owned value.
/// ```
/// #[derive(rust_embed::RustEmbed)]
/// pub struct Icons;
/// pub struct AssetA;
/// pub struct AssetB;
/// app.extend_assets(gpui::embed::iter_assets::<Self>().filter_map(label_embedded! {
/// 	"icons/a.svg" => AssetA,
/// 	"icons/b.svg" => AssetB
/// }));
/// ```
#[macro_export]
macro_rules! embed_asset_labels {
	($($path:literal => $asset_key:expr),+ $(,)?) => {
		|(path, entry)| match path.as_str() {
			$(
				$path => Some((gpui::GenericId::new($asset_key), entry)),
			)+
			_ => Some((gpui::GenericId::new(path), entry)),
		}
	}
}

/// Iterates all embedded data of a type
pub fn iter_embed<T: rust_embed::RustEmbed>()
-> impl Iterator<Item = (Cow<'static, str>, Cow<'static, [u8]>)> + 'static {
    T::iter().filter_map(|path| {
        let file = T::get(path.as_ref())?;
        Some((path, file.data))
    })
}

/// Iterates all embedded data of a type, converting into gpui typed formats
pub fn iter_assets<T: rust_embed::RustEmbed>()
-> impl Iterator<Item = (SharedString, AssetEntry)> + 'static {
    iter_embed::<T>().map(|(path, data)| (path.into(), AssetEntry::PreLoaded(data)))
}

/// Iterates all embedded data of a type, mapping into raw data for usage in [add_fonts](crate::TextSystem::add_fonts).
pub fn iter_fonts<T: rust_embed::RustEmbed>() -> impl Iterator<Item = Cow<'static, [u8]>> + 'static
{
    iter_embed::<T>().map(|(_, data)| data)
}
