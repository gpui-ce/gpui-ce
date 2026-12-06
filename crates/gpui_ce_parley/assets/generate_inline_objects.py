"""Regenerate inline-objects.ttf with FontTools."""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


def main():
    builder = FontBuilder(1000, isTTF=True)
    glyphs = [".notdef", "object"]
    builder.setupGlyphOrder(glyphs)
    builder.setupCharacterMap({0xFFFC: "object"})
    builder.setupGlyf({name: TTGlyphPen(None).glyph() for name in glyphs})
    builder.setupHorizontalMetrics({name: (0, 0) for name in glyphs})
    builder.setupHorizontalHeader(ascent=0, descent=0)
    builder.setupNameTable({"familyName": "GPUI Inline Objects", "styleName": "Regular"})
    builder.setupOS2()
    builder.setupPost()

    builder.font.recalcTimestamp = False
    builder.font["head"].created = builder.font["head"].modified = 2082844800
    builder.save(Path(__file__).with_name("inline-objects.ttf"))


if __name__ == "__main__":
    main()
