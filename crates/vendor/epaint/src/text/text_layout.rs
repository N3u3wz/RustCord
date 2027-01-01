use std::ops::RangeInclusive;
use std::sync::Arc;

use emath::{pos2, vec2, Align, NumExt, Pos2, Rect, Vec2};

use crate::{
    stroke::PathStroke,
    text::font::{Font, UvRect},
    Color32, Mesh, Stroke, Vertex,
};

use super::{BidiMode, FontsImpl, Galley, Glyph, LayoutJob, LayoutSection, Row, RowVisuals};

// ----------------------------------------------------------------------------

/// Represents GUI scale and convenience methods for rounding to pixels.
#[derive(Clone, Copy)]
struct PointScale {
    pub pixels_per_point: f32,
}

impl PointScale {
    #[inline(always)]
    pub fn new(pixels_per_point: f32) -> Self {
        Self { pixels_per_point }
    }

    #[inline(always)]
    pub fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point
    }

    #[inline(always)]
    pub fn round_to_pixel(&self, point: f32) -> f32 {
        (point * self.pixels_per_point).round() / self.pixels_per_point
    }

    #[inline(always)]
    pub fn floor_to_pixel(&self, point: f32) -> f32 {
        (point * self.pixels_per_point).floor() / self.pixels_per_point
    }
}

// ----------------------------------------------------------------------------

/// Temporary storage before line-wrapping.
#[derive(Clone)]
struct Paragraph {
    rtl: bool,
    /// Start of the next glyph to be added.
    pub cursor_x: f32,

    /// This is included in case there are no glyphs
    pub section_index_at_start: u32,

    pub glyphs: Vec<Glyph>,

    /// In case of an empty paragraph ("\n"), use this as height.
    pub empty_paragraph_height: f32,

    /// RustCord: glyph index ranges occupied by multi-codepoint native emoji
    /// sequences so BiDi analysis treats each emoji as a single neutral object
    /// (`U+FFFC`) instead of letting ZWJ/flags leak bidi classes.
    emoji_ranges: Vec<std::ops::Range<usize>>,
}

impl Paragraph {
    pub fn from_section_index(section_index_at_start: u32) -> Self {
        Self {
            rtl: false,
            cursor_x: 0.0,
            section_index_at_start,
            glyphs: vec![],
            empty_paragraph_height: 0.0,
            emoji_ranges: vec![],
        }
    }
}

/// Layout text into a [`Galley`].
///
/// In most cases you should use [`crate::Fonts::layout_job`] instead
/// since that memoizes the input, making subsequent layouting of the same text much faster.
pub fn layout(fonts: &mut FontsImpl, job: Arc<LayoutJob>) -> Galley {
    if job.wrap.max_rows == 0 {
        // Early-out: no text
        return Galley {
            job,
            rows: Default::default(),
            rect: Rect::from_min_max(Pos2::ZERO, Pos2::ZERO),
            mesh_bounds: Rect::NOTHING,
            num_vertices: 0,
            num_indices: 0,
            pixels_per_point: fonts.pixels_per_point(),
            elided: true,
        };
    }

    // For most of this we ignore the y coordinate:

    let mut paragraphs = vec![Paragraph::from_section_index(0)];
    // RustCord: where the last shaped run ends in the job's text (a run can
    // go on into the sections after its own, see `layout_shaped_run`).
    let mut shaped_end = 0;
    for (section_index, section) in job.sections.iter().enumerate() {
        layout_section(fonts, &job, section_index as u32, section, &mut paragraphs, &mut shaped_end);
    }
    for paragraph in &mut paragraphs {
        resolve_bidi_levels(fonts, &job, paragraph);
    }

    let point_scale = PointScale::new(fonts.pixels_per_point());

    let mut elided = false;
    let mut rows = rows_from_paragraphs(paragraphs, &job, &mut elided);
    if elided {
        if let Some(last_row) = rows.last_mut() {
            replace_last_glyph_with_overflow_character(fonts, &job, last_row);
            if let Some(last) = last_row.glyphs.last() {
                last_row.rect.max.x = last.max_x();
            }
        }
    }
    for row in &mut rows {
        reorder_bidi_row(point_scale, row);
        if row.paragraph_rtl && job.bidi == BidiMode::Start && job.wrap.max_width.is_finite() {
            let dx = point_scale.round_to_pixel((job.wrap.max_width - row.rect.right()).max(0.0));
            row.rect = row.rect.translate(vec2(dx, 0.0));
            for glyph in &mut row.glyphs {
                glyph.pos.x += dx;
            }
        }
    }

    let justify = job.justify && job.wrap.max_width.is_finite();

    if justify || job.halign != Align::LEFT {
        let num_rows = rows.len();
        for (i, row) in rows.iter_mut().enumerate() {
            let is_last_row = i + 1 == num_rows;
            let justify_row = justify && !row.ends_with_newline && !is_last_row;
            halign_and_justify_row(
                point_scale,
                row,
                job.halign,
                job.wrap.max_width,
                justify_row,
            );
        }
    }

    // Calculate the Y positions and tessellate the text:
    galley_from_rows(point_scale, job, rows, elided)
}

// Ignores the Y coordinate.
fn layout_section(
    fonts: &mut FontsImpl,
    job: &LayoutJob,
    section_index: u32,
    section: &LayoutSection,
    out_paragraphs: &mut Vec<Paragraph>,
    shaped_end: &mut usize,
) {
    let LayoutSection {
        leading_space,
        byte_range,
        format,
    } = section;
    let pixels_per_point = fonts.pixels_per_point();
    let font = fonts.font(&format.font_id);
    let line_height = section
        .format
        .line_height
        .unwrap_or_else(|| font.row_height());
    let extra_letter_spacing = section.format.extra_letter_spacing;

    let mut paragraph = out_paragraphs.last_mut().unwrap();
    if paragraph.glyphs.is_empty() {
        paragraph.empty_paragraph_height = line_height; // TODO(emilk): replace this hack with actually including `\n` in the glyphs?
    }

    paragraph.cursor_x += leading_space;

    let mut last_glyph_id = None;

    // RustCord: emoji are pictures (see `crate::emoji`). Each sequence gets a
    // square gap on its first character and nothing for the rest; the
    // tessellator draws the picture into the gap.
    let section_text = &job.text[byte_range.clone()];
    let emoji = crate::emoji::enabled()
        && format.font_id.size >= crate::emoji::MIN_FONT_SIZE
        && format.color != Color32::TRANSPARENT
        && crate::emoji::may_contain(section_text);
    let emoji_chars: Vec<char> = if emoji { section_text.chars().collect() } else { Vec::new() };
    // Characters left of the sequence being skipped.
    let mut emoji_rest = 0usize;
    let section_start = byte_range.start;

    for (chr_index, (byte, chr)) in section_text.char_indices().enumerate() {
        if section_start + byte < *shaped_end {
            continue; // laid out with its run
        }
        // RustCord: one picture for the whole section (see `TextFormat::picture`).
        if 0.0 < format.picture {
            let advance_width = if chr_index == 0 { format.picture } else { 0.0 };
            push_gap(font, paragraph, section_index, chr, advance_width, line_height, pixels_per_point);
            continue;
        }
        if emoji_rest == 0 && starts_shaped_run(chr) {
            if let Some(end) = layout_shaped_run(font, job, section_index, section_start + byte, paragraph, line_height, pixels_per_point) {
                *shaped_end = end;
                last_glyph_id = None;
                continue;
            }
        }
        if job.break_on_newline && chr == '\n' {
            emoji_rest = 0;
            out_paragraphs.push(Paragraph::from_section_index(section_index));
            paragraph = out_paragraphs.last_mut().unwrap();
            paragraph.empty_paragraph_height = line_height; // TODO(emilk): replace this hack with actually including `\n` in the glyphs?
        } else if emoji && (emoji_rest > 0 || crate::emoji::emoji_len(&emoji_chars, chr_index).is_some()) {
            let advance_width = if emoji_rest > 0 {
                emoji_rest -= 1;
                0.0
            } else {
                let len = crate::emoji::emoji_len(&emoji_chars, chr_index).unwrap_or(1);
                let gstart = paragraph.glyphs.len();
                paragraph.emoji_ranges.push(gstart..gstart + len);
                emoji_rest = len - 1;
                crate::emoji::advance(format.font_id.size)
            };
            push_gap(font, paragraph, section_index, chr, advance_width, line_height, pixels_per_point);
            last_glyph_id = None;
        } else {
            if next_is_combining_mark(section_text, byte + chr.len_utf8()) && !is_combining_mark(chr) && !chr.is_control() {
                if let Some(end) = layout_combining_cluster(font, job, section_index, section_start + byte, paragraph, line_height, pixels_per_point) {
                    *shaped_end = end;
                    last_glyph_id = None;
                    continue;
                }
            }
            let (font_impl, glyph_info) = font.font_impl_and_glyph_info(chr);
            if let Some(font_impl) = font_impl {
                if let Some(last_glyph_id) = last_glyph_id {
                    paragraph.cursor_x += font_impl.pair_kerning(last_glyph_id, glyph_info.id);
                    paragraph.cursor_x += extra_letter_spacing;
                }
            }

            let mut uv_rect = glyph_info.uv_rect;
            let x_whole = place_on_pixel_grid(paragraph.cursor_x * pixels_per_point, &mut uv_rect);

            paragraph.glyphs.push(Glyph {
                chr,
                pos: pos2(x_whole / pixels_per_point, f32::NAN),
                advance_width: glyph_info.advance_width,
                line_height,
                font_impl_height: font_impl.map_or(0.0, |f| f.row_height()),
                font_impl_ascent: font_impl.map_or(0.0, |f| f.ascent()),
                font_height: font.row_height(),
                font_ascent: font.ascent(),
                uv_rect,
                section_index,
                bidi_level: 0,
                unsnapped: false,
            });

            // RustCord: the pen keeps its fractional position (each glyph is
            // drawn at the nearest pixel), so a line is as wide as in a browser
            // instead of every advance being rounded.
            paragraph.cursor_x += glyph_info.advance_width;
            last_glyph_id = Some(glyph_info.id);
        }
    }
}

/// RustCord: a character a picture is drawn for, with no glyph of its own:
/// `advance_width` of room, from a whole pixel on. With none (the rest of an
/// emoji) it is where the one before it ends: a pixel further on could be over
/// the edge, and the row would break inside the emoji.
fn push_gap(
    font: &Font,
    paragraph: &mut Paragraph,
    section_index: u32,
    chr: char,
    advance_width: f32,
    line_height: f32,
    pixels_per_point: f32,
) {
    let x = match paragraph.glyphs.last() {
        Some(before) if advance_width == 0.0 => before.max_x(),
        _ => (paragraph.cursor_x * pixels_per_point).round() / pixels_per_point,
    };
    paragraph.glyphs.push(Glyph {
        chr,
        pos: pos2(x, f32::NAN),
        advance_width,
        line_height,
        font_impl_height: font.row_height(),
        font_impl_ascent: font.ascent(),
        font_height: font.row_height(),
        font_ascent: font.ascent(),
        uv_rect: Default::default(),
        section_index,
        bidi_level: 0,
        unsnapped: false,
    });
    paragraph.cursor_x += advance_width;
}

/// RustCord: subpixel positioning. A glyph sits on the whole pixel left of
/// the pen (`x_pixels`), shifted right by the nearest third of a pixel of the
/// remainder: glyph images have a texel per LCD subpixel (see
/// `FontImpl::allocate_glyph`), so that is one or two texels. Returns the
/// whole pixel.
fn place_on_pixel_grid(x_pixels: f32, uv_rect: &mut UvRect) -> f32 {
    let mut x_whole = x_pixels.floor();
    let mut third = ((x_pixels - x_whole) * 3.0).round() as u16;
    if third >= 3 {
        third = 0;
        x_whole += 1.0;
    }
    if third != 0 && !uv_rect.is_nothing() && uv_rect.min[0] >= third {
        uv_rect.min[0] -= third;
        uv_rect.max[0] -= third;
    }
    x_whole
}

/// RustCord: a letter of a script whose letters join (bidi class AL: Arabic,
/// Syriac, Thaana, N'Ko) or of a Brahmic script (see [`is_brahmic`]), which
/// starts a run laid out by [`layout_shaped_run`]. Such letters are as wide
/// as their word shapes them: [`crate::text::Fonts::glyph_width`] gives a letter's
/// width alone.
pub fn starts_shaped_run(c: char) -> bool {
    is_brahmic(c) || c >= '\u{600}' && unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::AL
}

/// RustCord: what a shaped run goes on with: more such letters, the marks on
/// them and the joiners between them.
pub fn continues_shaped_run(c: char) -> bool {
    use unicode_bidi::BidiClass::{AL, NSM};
    matches!(c, '\u{200C}' | '\u{200D}') || is_brahmic(c) || matches!(unicode_bidi::bidi_class(c), AL | NSM)
}

/// RustCord: the scripts of South and South-East Asia, written left to right,
/// whose letters change with their neighbours: consonants join into
/// conjuncts, and vowel signs go before, above or below the consonant they
/// follow in the text. Devanagari to Sinhala (Bengali, Tamil, Telugu…), Thai,
/// Lao, Tibetan, Myanmar and Khmer.
fn is_brahmic(c: char) -> bool {
    matches!(c, '\u{900}'..='\u{DFF}' | '\u{E00}'..='\u{FFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}')
}

/// RustCord: a combining mark drawn on the character before it (accents,
/// stacked "Zalgo" marks, Hebrew points...): bidi class NSM, without the
/// variation selectors, which belong to emoji sequences. Nothing before
/// U+0300 is one, so most text pays a single compare.
fn is_combining_mark(c: char) -> bool {
    c >= '\u{300}'
        && unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::NSM
        && !matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// RustCord: whether `text[after..]` starts with a combining mark. A
/// character from U+0300 on starts with a byte from 0xCC on in UTF-8, so
/// other text is ruled out by one byte compare, without decoding.
fn next_is_combining_mark(text: &str, after: usize) -> bool {
    text.as_bytes().get(after).is_some_and(|&b| b >= 0xCC) && text[after..].chars().next().is_some_and(is_combining_mark)
}

/// RustCord: lays out a run of joining letters from `start` as a whole
/// (laid out a character at a time they would all take their standalone
/// forms): shaped (see `FontImpl::shape_run`), one glyph per character in the
/// text's order, the first of each cluster carrying its picture and width and
/// the rest none, at the cluster's end (so a row's last glyph ends where its
/// ink does). Left-to-right clusters go on the pixel grid here, like other
/// glyphs; right-to-left ones once [`reorder_bidi_row`] has put them in
/// visual order.
///
/// `start` is a byte of the job's text. The run goes on into the sections
/// after its own while they are in the same font, so a name coloured letter
/// by letter (a section per letter) joins as one word; each character keeps
/// its own section, and so its colour. Where the font changes inside a word
/// (a bold part), the letters on both sides take the forms their neighbours
/// call for, as in a browser. Returns where the run ends in the job's text,
/// or `None` when no font draws its first letter.
fn layout_shaped_run(
    font: &Font,
    job: &LayoutJob,
    section_index: u32,
    start: usize,
    paragraph: &mut Paragraph,
    line_height: f32,
    pixels_per_point: f32,
) -> Option<usize> {
    let text = job.text.as_str();
    let first = text[start..].chars().next()?;
    let font_impl = font.font_impl_for(first)?;
    let ltr = is_brahmic(first);
    let sections = &job.sections;
    let format = &sections.get(section_index as usize)?.format;
    // As far as this font draws it, through the sections after this one
    // that go on in the same font.
    let mut limit = sections[section_index as usize].byte_range.end;
    let mut next = section_index as usize + 1;
    let mut end = start;
    loop {
        if let Some((i, _)) = text[end..limit].char_indices().find(|&(_, c)| !(continues_shaped_run(c) && font_impl.covers(c))) {
            end += i;
            break;
        }
        end = limit;
        let same_font = |s: &&LayoutSection| {
            s.byte_range.start == limit && s.leading_space == 0.0 && s.format.font_id == format.font_id && s.format.line_height == format.line_height
        };
        match sections.get(next).filter(same_font) {
            Some(section) => {
                limit = section.byte_range.end;
                next += 1;
            }
            None => break,
        }
    }
    let clusters = font_impl.shape_run(&text[start..end], &text[..start], &text[end..])?;
    push_shaped_clusters(font, font_impl, job, start..end, section_index, clusters, ltr, paragraph, line_height, pixels_per_point);
    Some(end)
}

/// RustCord: lays out a character and the combining marks after it as one
/// shaped cluster, so the font's mark positioning puts the marks on the
/// letter and stacks them on each other (laid out a character at a time they
/// would all land in the same spot). Like a browser, it takes the whole
/// cluster from the first font that draws every character of it. `start` is
/// a byte of the job's text, in section `section_index`. Returns where the
/// cluster ends in the job's text, or `None` when no one font draws all of it.
fn layout_combining_cluster(
    font: &Font,
    job: &LayoutJob,
    section_index: u32,
    start: usize,
    paragraph: &mut Paragraph,
    line_height: f32,
    pixels_per_point: f32,
) -> Option<usize> {
    let section_end = job.sections.get(section_index as usize)?.byte_range.end;
    let text = &job.text[..section_end];
    let base = text[start..].chars().next()?;
    let after_base = start + base.len_utf8();
    let end = text[after_base..]
        .char_indices()
        .find(|&(_, c)| !is_combining_mark(c))
        .map_or(text.len(), |(i, _)| after_base + i);
    let font_impl = font.font_impl_for_all(&text[start..end])?;
    let clusters = font_impl.shape_run(&text[start..end], "", "")?;
    let ltr = !(base >= '\u{590}' && matches!(unicode_bidi::bidi_class(base), unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL));
    push_shaped_clusters(font, font_impl, job, start..end, section_index, clusters, ltr, paragraph, line_height, pixels_per_point);
    Some(end)
}

/// RustCord: puts shaped clusters of `job.text[range]`, which starts in
/// section `section_index`, in the paragraph (see [`layout_shaped_run`]).
#[allow(clippy::too_many_arguments)]
fn push_shaped_clusters(
    font: &Font,
    font_impl: &crate::text::font::FontImpl,
    job: &LayoutJob,
    range: std::ops::Range<usize>,
    mut section_index: u32,
    clusters: Vec<crate::text::font::ShapedCluster>,
    ltr: bool,
    paragraph: &mut Paragraph,
    line_height: f32,
    pixels_per_point: f32,
) {
    let (start, end) = (range.start, range.end);
    let text = job.text.as_str();
    let mut byte = start;
    for cluster in clusters {
        let cluster_end = (byte + cluster.byte_len).min(end);
        let mut uv_rect = cluster.uv_rect;
        let x = if ltr {
            place_on_pixel_grid(paragraph.cursor_x * pixels_per_point, &mut uv_rect) / pixels_per_point
        } else {
            paragraph.cursor_x
        };
        for (i, (offset, chr)) in text[byte..cluster_end].char_indices().enumerate() {
            // (A run that goes on into the next sections: each character in its own.)
            while job.sections[section_index as usize].byte_range.end <= byte + offset && section_index as usize + 1 < job.sections.len() {
                section_index += 1;
            }
            let first = i == 0;
            paragraph.glyphs.push(Glyph {
                chr,
                pos: pos2(if first { x } else { paragraph.cursor_x + cluster.advance_width }, f32::NAN),
                advance_width: if first { cluster.advance_width } else { 0.0 },
                line_height,
                font_impl_height: font_impl.row_height(),
                font_impl_ascent: font_impl.ascent(),
                font_height: font.row_height(),
                font_ascent: font.ascent(),
                uv_rect: if first { uv_rect } else { UvRect::default() },
                section_index,
                bidi_level: 0,
                unsnapped: !ltr,
            });
        }
        paragraph.cursor_x += cluster.advance_width;
        byte = cluster_end;
    }
}

/// RustCord: the Unicode bidirectional algorithm over a paragraph that has
/// right-to-left text. Each glyph gets its level, for
/// [`reorder_bidi_row`], and brackets inside right-to-left text are drawn
/// mirrored, as browsers do (rule L4). Other paragraphs keep level 0 and cost
/// one compare per character.
fn resolve_bidi_levels(fonts: &mut FontsImpl, job: &LayoutJob, paragraph: &mut Paragraph) {
    if !paragraph.glyphs.iter().any(|g| turns_right_to_left(g.chr)) {
        return;
    }
    // The controls around mentions and the neutral objects in place of
    // pictures/native emojis are only for bidi. Keep the original text and
    // cursor indices.
    let mut text = String::new();
    let mut bytes = Vec::with_capacity(paragraph.glyphs.len());
    let mut isolated = None;
    let mut next_emoji = 0usize;
    let mut i = 0usize;
    while i < paragraph.glyphs.len() {
        while next_emoji < paragraph.emoji_ranges.len() && paragraph.emoji_ranges[next_emoji].end <= i {
            next_emoji += 1;
        }
        if job.bidi != BidiMode::LeftToRight {
            if let Some(range) = paragraph.emoji_ranges.get(next_emoji) {
                if range.start == i {
                    if isolated.is_some() {
                        text.push('\u{2069}');
                        isolated = None;
                    }
                    let byte = text.len();
                    text.push('\u{FFFC}');
                    let end = range.end.min(paragraph.glyphs.len());
                    bytes.extend(std::iter::repeat_n(byte, end - i));
                    i = end;
                    next_emoji += 1;
                    continue;
                }
            }
        }
        let glyph = &paragraph.glyphs[i];
        let format = &job.sections[glyph.section_index as usize].format;
        let next = format.isolate.then_some(glyph.section_index);
        if next != isolated {
            if isolated.is_some() {
                text.push('\u{2069}');
            }
            if next.is_some() {
                text.push('\u{2068}');
            }
            isolated = next;
        }
        bytes.push(text.len());
        text.push(if job.bidi != BidiMode::LeftToRight && format.picture > 0.0 { '\u{FFFC}' } else { glyph.chr });
        i += 1;
    }
    if isolated.is_some() {
        text.push('\u{2069}');
    }
    let base = (job.bidi == BidiMode::LeftToRight).then(unicode_bidi::Level::ltr);
    let info = unicode_bidi::BidiInfo::new(&text, base);
    paragraph.rtl = info.paragraphs.first().is_some_and(|p| p.level.is_rtl());
    for (glyph, byte) in paragraph.glyphs.iter_mut().zip(bytes) {
        glyph.bidi_level = info.levels[byte].number();
        let Some(mirrored) = mirror(glyph.chr).filter(|_| glyph.is_rtl()) else { continue };
        let Some(section) = job.sections.get(glyph.section_index as usize) else { continue };
        if 0.0 < section.format.picture {
            // (Its characters aren't drawn: the first keeps the picture's width.)
            continue;
        }
        let (_, mirrored) = fonts.font(&section.format.font_id).font_impl_and_glyph_info(mirrored);
        glyph.uv_rect = mirrored.uv_rect;
        glyph.advance_width = mirrored.advance_width;
        // Placed on the pixel grid again when the row is put in visual order.
        glyph.unsnapped = true;
    }
}

/// RustCord: a character that makes the text around it run right to left
/// (a Hebrew or Arabic letter, or a right-to-left embedding).
fn turns_right_to_left(c: char) -> bool {
    use unicode_bidi::BidiClass::{AL, R, RLE, RLI, RLO};
    c >= '\u{590}' && matches!(unicode_bidi::bidi_class(c), R | AL | RLE | RLO | RLI)
}

/// RustCord: whether anything in `text` runs right to left (see
/// [`bidi_levels`]); a byte compare for most text.
pub fn has_right_to_left(text: &str) -> bool {
    // (Characters from U+0580 on start with a byte from 0xD6 on in UTF-8.)
    text.bytes().any(|b| b >= 0xD6) && text.chars().any(turns_right_to_left)
}

/// RustCord: each character's level in the bidirectional algorithm (odd:
/// right to left) in a left-to-right line, as [`layout`] resolves them, for
/// text drawn in pieces (text between pictures) that have to be put in
/// visual order. `None` when nothing in `text` runs right to left, which
/// costs a byte compare for most text.
pub fn bidi_levels(text: &str) -> Option<Vec<u8>> {
    if !has_right_to_left(text) {
        return None;
    }
    let info = unicode_bidi::BidiInfo::new(text, Some(unicode_bidi::Level::ltr()));
    Some(text.char_indices().map(|(byte, _)| info.levels[byte].number()).collect())
}

/// RustCord: like `bidi_levels`, with the first strong letter deciding
/// the direction. The bool says whether the line starts on the right.
pub fn plaintext_levels(text: &str) -> Option<(bool, Vec<u8>)> {
    if !has_right_to_left(text) {
        return None;
    }
    let info = unicode_bidi::BidiInfo::new(text, None);
    let rtl = info.paragraphs.first()?.level.is_rtl();
    Some((rtl, text.char_indices().map(|(byte, _)| info.levels[byte].number()).collect()))
}

/// RustCord: the order to draw runs at `levels` in, left to right (rule L2
/// of the bidirectional algorithm).
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let levels: Vec<unicode_bidi::Level> = levels.iter().map(|&l| unicode_bidi::Level::new(l).unwrap_or_else(|_| unicode_bidi::Level::ltr())).collect();
    unicode_bidi::BidiInfo::reorder_visual(&levels)
}

/// RustCord: every punctuation bracket and angle bracket that has a mirror
/// image in Unicode (the Bidi_Mirroring_Glyph property, BidiMirroring.txt),
/// each way round and sorted by the first character for binary search.
static MIRRORED: [(char, char); 146] = [
    ('(', ')'),
    (')', '('),
    ('<', '>'),
    ('>', '<'),
    ('[', ']'),
    (']', '['),
    ('{', '}'),
    ('}', '{'),
    ('«', '»'),
    ('»', '«'),
    ('༺', '༻'),
    ('༻', '༺'),
    ('༼', '༽'),
    ('༽', '༼'),
    ('᚛', '᚜'),
    ('᚜', '᚛'),
    ('‹', '›'),
    ('›', '‹'),
    ('⁅', '⁆'),
    ('⁆', '⁅'),
    ('⁽', '⁾'),
    ('⁾', '⁽'),
    ('₍', '₎'),
    ('₎', '₍'),
    ('⌈', '⌉'),
    ('⌉', '⌈'),
    ('⌊', '⌋'),
    ('⌋', '⌊'),
    ('〈', '〉'),
    ('〉', '〈'),
    ('❨', '❩'),
    ('❩', '❨'),
    ('❪', '❫'),
    ('❫', '❪'),
    ('❬', '❭'),
    ('❭', '❬'),
    ('❮', '❯'),
    ('❯', '❮'),
    ('❰', '❱'),
    ('❱', '❰'),
    ('❲', '❳'),
    ('❳', '❲'),
    ('❴', '❵'),
    ('❵', '❴'),
    ('⟅', '⟆'),
    ('⟆', '⟅'),
    ('⟦', '⟧'),
    ('⟧', '⟦'),
    ('⟨', '⟩'),
    ('⟩', '⟨'),
    ('⟪', '⟫'),
    ('⟫', '⟪'),
    ('⟬', '⟭'),
    ('⟭', '⟬'),
    ('⟮', '⟯'),
    ('⟯', '⟮'),
    ('⦃', '⦄'),
    ('⦄', '⦃'),
    ('⦅', '⦆'),
    ('⦆', '⦅'),
    ('⦇', '⦈'),
    ('⦈', '⦇'),
    ('⦉', '⦊'),
    ('⦊', '⦉'),
    ('⦋', '⦌'),
    ('⦌', '⦋'),
    ('⦍', '⦐'),
    ('⦎', '⦏'),
    ('⦏', '⦎'),
    ('⦐', '⦍'),
    ('⦑', '⦒'),
    ('⦒', '⦑'),
    ('⦓', '⦔'),
    ('⦔', '⦓'),
    ('⦕', '⦖'),
    ('⦖', '⦕'),
    ('⦗', '⦘'),
    ('⦘', '⦗'),
    ('⧘', '⧙'),
    ('⧙', '⧘'),
    ('⧚', '⧛'),
    ('⧛', '⧚'),
    ('⧼', '⧽'),
    ('⧽', '⧼'),
    ('⸂', '⸃'),
    ('⸃', '⸂'),
    ('⸄', '⸅'),
    ('⸅', '⸄'),
    ('⸉', '⸊'),
    ('⸊', '⸉'),
    ('⸌', '⸍'),
    ('⸍', '⸌'),
    ('⸜', '⸝'),
    ('⸝', '⸜'),
    ('⸠', '⸡'),
    ('⸡', '⸠'),
    ('⸢', '⸣'),
    ('⸣', '⸢'),
    ('⸤', '⸥'),
    ('⸥', '⸤'),
    ('⸦', '⸧'),
    ('⸧', '⸦'),
    ('⸨', '⸩'),
    ('⸩', '⸨'),
    ('⹕', '⹖'),
    ('⹖', '⹕'),
    ('⹗', '⹘'),
    ('⹘', '⹗'),
    ('⹙', '⹚'),
    ('⹚', '⹙'),
    ('⹛', '⹜'),
    ('⹜', '⹛'),
    ('〈', '〉'),
    ('〉', '〈'),
    ('《', '》'),
    ('》', '《'),
    ('「', '」'),
    ('」', '「'),
    ('『', '』'),
    ('』', '『'),
    ('【', '】'),
    ('】', '【'),
    ('〔', '〕'),
    ('〕', '〔'),
    ('〖', '〗'),
    ('〗', '〖'),
    ('〘', '〙'),
    ('〙', '〘'),
    ('〚', '〛'),
    ('〛', '〚'),
    ('﹙', '﹚'),
    ('﹚', '﹙'),
    ('﹛', '﹜'),
    ('﹜', '﹛'),
    ('﹝', '﹞'),
    ('﹞', '﹝'),
    ('（', '）'),
    ('）', '（'),
    ('［', '］'),
    ('］', '［'),
    ('｛', '｝'),
    ('｝', '｛'),
    ('｟', '｠'),
    ('｠', '｟'),
    ('｢', '｣'),
    ('｣', '｢'),
];

/// RustCord: the other half of a bracket pair (Unicode's Bidi_Mirroring_Glyph).
fn mirror(c: char) -> Option<char> {
    MIRRORED.binary_search_by_key(&c, |&(from, _)| from).ok().map(|i| MIRRORED[i].1)
}

/// RustCord: puts a row with right-to-left text in visual order (rules L1
/// and L2 of the bidirectional algorithm). Only positions change: the glyphs
/// stay in the text's order, for the cursor and selection. A left-to-right
/// stretch keeps its spacing (kerning) and moves by whole pixels; other
/// glyphs go one after another, shaped clusters to the nearest third of a
/// pixel so joined letters meet.
fn reorder_bidi_row(point_scale: PointScale, row: &mut Row) {
    if !row.paragraph_rtl && !row.glyphs.iter().any(Glyph::is_rtl) {
        return;
    }
    // L1: whitespace that ends the row takes the paragraph's level.
    for glyph in row.glyphs.iter_mut().rev().take_while(|g| g.chr.is_whitespace()) {
        glyph.bidi_level = u8::from(row.paragraph_rtl);
    }
    let levels: Vec<unicode_bidi::Level> = row
        .glyphs
        .iter()
        .map(|g| unicode_bidi::Level::new(g.bidi_level).unwrap_or_else(|_| unicode_bidi::Level::ltr()))
        .collect();
    let order = unicode_bidi::BidiInfo::reorder_visual(&levels);
    let logical_x: Vec<f32> = row.glyphs.iter().map(|g| g.pos.x).collect();
    let pixels_per_point = point_scale.pixels_per_point();

    let mut pen = row.rect.min.x;
    for (k, &i) in order.iter().enumerate() {
        let glyph = &mut row.glyphs[i];
        // The room it takes: up to the next glyph when that comes next in
        // the text too, else its advance.
        let width = if !glyph.is_rtl() && order.get(k + 1) == Some(&(i + 1)) {
            logical_x[i + 1] - logical_x[i]
        } else {
            glyph.advance_width
        };
        if glyph.unsnapped {
            glyph.pos.x = place_on_pixel_grid(pen * pixels_per_point, &mut glyph.uv_rect) / pixels_per_point;
            glyph.unsnapped = false;
        } else {
            glyph.pos.x = point_scale.round_to_pixel(pen);
        }
        pen += width;
    }
    row.rect.max.x = row.glyphs.iter().map(Glyph::max_x).fold(row.rect.min.x, f32::max);
}

impl Galley {
    /// RustCord: a piece of one section, for a link or selectable span in a
    /// message. Keep the shaping, positions and levels from the whole line.
    pub fn inline_piece(&self, glyphs: &[Glyph]) -> (f32, Arc<Self>) {
        let format = self.job.sections[glyphs[0].section_index as usize].format.clone();
        let mut job = LayoutJob::single_section(glyphs.iter().map(|g| g.chr).collect(), format);
        job.round_output_size_to_nearest_ui_point = false;
        let left = glyphs.iter().map(|g| g.pos.x).fold(f32::INFINITY, f32::min);
        let right = glyphs.iter().map(Glyph::max_x).fold(left, f32::max);
        let mut glyphs = glyphs.to_vec();
        for glyph in &mut glyphs {
            glyph.section_index = 0;
            glyph.pos.x -= left;
        }
        let row = Row {
            section_index_at_start: 0,
            paragraph_rtl: glyphs[0].is_rtl(),
            glyphs,
            visuals: Default::default(),
            rect: rect_from_x_range(0.0..=right - left),
            ends_with_newline: false,
        };
        (left, Arc::new(galley_from_rows(PointScale::new(self.pixels_per_point), job.into(), vec![row], false)))
    }
}

/// We ignore y at this stage
fn rect_from_x_range(x_range: RangeInclusive<f32>) -> Rect {
    Rect::from_x_y_ranges(x_range, 0.0..=0.0)
}

// Ignores the Y coordinate.
fn rows_from_paragraphs(
    paragraphs: Vec<Paragraph>,
    job: &LayoutJob,
    elided: &mut bool,
) -> Vec<Row> {
    let num_paragraphs = paragraphs.len();

    let mut rows = vec![];

    for (i, paragraph) in paragraphs.into_iter().enumerate() {
        if job.wrap.max_rows <= rows.len() {
            *elided = true;
            break;
        }

        let is_last_paragraph = (i + 1) == num_paragraphs;

        if paragraph.glyphs.is_empty() {
            rows.push(Row {
                section_index_at_start: paragraph.section_index_at_start,
                glyphs: vec![],
                visuals: Default::default(),
                rect: Rect::from_min_size(
                    pos2(paragraph.cursor_x, 0.0),
                    vec2(0.0, paragraph.empty_paragraph_height),
                ),
                paragraph_rtl: paragraph.rtl,
                ends_with_newline: !is_last_paragraph,
            });
        } else {
            let paragraph_max_x = paragraph.glyphs.last().unwrap().max_x();
            if paragraph_max_x <= job.effective_wrap_width() {
                // Early-out optimization: the whole paragraph fits on one row.
                let paragraph_min_x = paragraph.glyphs[0].pos.x;
                rows.push(Row {
                    section_index_at_start: paragraph.section_index_at_start,
                    glyphs: paragraph.glyphs,
                    visuals: Default::default(),
                    rect: rect_from_x_range(paragraph_min_x..=paragraph_max_x),
                    paragraph_rtl: paragraph.rtl,
                    ends_with_newline: !is_last_paragraph,
                });
            } else {
                line_break(&paragraph, job, &mut rows, elided);
                rows.last_mut().unwrap().ends_with_newline = !is_last_paragraph;
            }
        }
    }

    rows
}

fn line_break(paragraph: &Paragraph, job: &LayoutJob, out_rows: &mut Vec<Row>, elided: &mut bool) {
    let wrap_width = job.effective_wrap_width();

    // Keeps track of good places to insert row break if we exceed `wrap_width`.
    let mut row_break_candidates = RowBreakCandidates::default();

    let mut first_row_indentation = paragraph.glyphs[0].pos.x;
    let mut row_start_x = 0.0;
    let mut row_start_idx = 0;

    for i in 0..paragraph.glyphs.len() {
        if job.wrap.max_rows <= out_rows.len() {
            *elided = true;
            break;
        }

        let potential_row_width = paragraph.glyphs[i].max_x() - row_start_x;

        if wrap_width < potential_row_width {
            // Row break:

            if first_row_indentation > 0.0
                && !row_break_candidates.has_good_candidate(job.wrap.break_anywhere)
            {
                // Allow the first row to be completely empty, because we know there will be more space on the next row:
                // TODO(emilk): this records the height of this first row as zero, though that is probably fine since first_row_indentation usually comes with a first_row_min_height.
                out_rows.push(Row {
                    section_index_at_start: paragraph.section_index_at_start,
                    glyphs: vec![],
                    visuals: Default::default(),
                    rect: rect_from_x_range(first_row_indentation..=first_row_indentation),
                    paragraph_rtl: paragraph.rtl,
                    ends_with_newline: false,
                });
                row_start_x += first_row_indentation;
                first_row_indentation = 0.0;
            } else if let Some(last_kept_index) = row_break_candidates.get(job.wrap.break_anywhere)
            {
                let glyphs: Vec<Glyph> = paragraph.glyphs[row_start_idx..=last_kept_index]
                    .iter()
                    .copied()
                    .map(|mut glyph| {
                        glyph.pos.x -= row_start_x;
                        glyph
                    })
                    .collect();

                let section_index_at_start = glyphs[0].section_index;
                let paragraph_min_x = glyphs[0].pos.x;
                let paragraph_max_x = glyphs.last().unwrap().max_x();

                out_rows.push(Row {
                    section_index_at_start,
                    glyphs,
                    visuals: Default::default(),
                    rect: rect_from_x_range(paragraph_min_x..=paragraph_max_x),
                    paragraph_rtl: paragraph.rtl,
                    ends_with_newline: false,
                });

                // Start a new row:
                row_start_idx = last_kept_index + 1;
                row_start_x = paragraph.glyphs[row_start_idx].pos.x;
                // (RustCord: the indentation was the first row's. Kept, it moved a later row
                // with a word too long for it to the left, out of its place.)
                first_row_indentation = 0.0;
                row_break_candidates.forget_before_idx(row_start_idx);
            } else {
                // Found no place to break, so we have to overrun wrap_width.
            }
        }

        row_break_candidates.add(i, &paragraph.glyphs[i..]);
    }

    if row_start_idx < paragraph.glyphs.len() {
        // Final row of text:

        if job.wrap.max_rows <= out_rows.len() {
            *elided = true; // can't fit another row
        } else {
            let glyphs: Vec<Glyph> = paragraph.glyphs[row_start_idx..]
                .iter()
                .copied()
                .map(|mut glyph| {
                    glyph.pos.x -= row_start_x;
                    glyph
                })
                .collect();

            let section_index_at_start = glyphs[0].section_index;
            let paragraph_min_x = glyphs[0].pos.x;
            let paragraph_max_x = glyphs.last().unwrap().max_x();

            out_rows.push(Row {
                section_index_at_start,
                glyphs,
                visuals: Default::default(),
                rect: rect_from_x_range(paragraph_min_x..=paragraph_max_x),
                paragraph_rtl: paragraph.rtl,
                ends_with_newline: false,
            });
        }
    }
}

/// Trims the last glyphs in the row and replaces it with an overflow character (e.g. `…`).
///
/// Called before we have any Y coordinates.
fn replace_last_glyph_with_overflow_character(
    fonts: &mut FontsImpl,
    job: &LayoutJob,
    row: &mut Row,
) {
    fn row_width(row: &Row) -> f32 {
        if let (Some(first), Some(last)) = (row.glyphs.first(), row.glyphs.last()) {
            last.max_x() - first.pos.x
        } else {
            0.0
        }
    }

    fn row_height(section: &LayoutSection, font: &Font) -> f32 {
        section
            .format
            .line_height
            .unwrap_or_else(|| font.row_height())
    }

    let Some(overflow_character) = job.wrap.overflow_character else {
        return;
    };

    // We always try to just append the character first:
    if let Some(last_glyph) = row.glyphs.last() {
        let section_index = last_glyph.section_index;
        let section = &job.sections[section_index as usize];
        let font = fonts.font(&section.format.font_id);
        let line_height = row_height(section, font);

        let (_, last_glyph_info) = font.font_impl_and_glyph_info(last_glyph.chr);

        let mut x = last_glyph.pos.x + last_glyph.advance_width;

        let (font_impl, replacement_glyph_info) = font.font_impl_and_glyph_info(overflow_character);

        {
            // Kerning:
            x += section.format.extra_letter_spacing;
            if let Some(font_impl) = font_impl {
                x += font_impl.pair_kerning(last_glyph_info.id, replacement_glyph_info.id);
            }
        }

        row.glyphs.push(Glyph {
            chr: overflow_character,
            pos: pos2(x, f32::NAN),
            advance_width: replacement_glyph_info.advance_width,
            line_height,
            font_impl_height: font_impl.map_or(0.0, |f| f.row_height()),
            font_impl_ascent: font_impl.map_or(0.0, |f| f.ascent()),
            font_height: font.row_height(),
            font_ascent: font.ascent(),
            uv_rect: replacement_glyph_info.uv_rect,
            section_index,
            bidi_level: 0,
            unsnapped: false,
        });
    } else {
        let section_index = row.section_index_at_start;
        let section = &job.sections[section_index as usize];
        let font = fonts.font(&section.format.font_id);
        let line_height = row_height(section, font);

        let x = 0.0; // TODO(emilk): heed paragraph leading_space 😬

        let (font_impl, replacement_glyph_info) = font.font_impl_and_glyph_info(overflow_character);

        row.glyphs.push(Glyph {
            chr: overflow_character,
            pos: pos2(x, f32::NAN),
            advance_width: replacement_glyph_info.advance_width,
            line_height,
            font_impl_height: font_impl.map_or(0.0, |f| f.row_height()),
            font_impl_ascent: font_impl.map_or(0.0, |f| f.ascent()),
            font_height: font.row_height(),
            font_ascent: font.ascent(),
            uv_rect: replacement_glyph_info.uv_rect,
            section_index,
            bidi_level: 0,
            unsnapped: false,
        });
    }

    if row_width(row) <= job.effective_wrap_width() || row.glyphs.len() == 1 {
        return; // we are done
    }

    // We didn't fit it. Remove it again…
    row.glyphs.pop();

    // …then go into a loop where we replace the last character with the overflow character
    // until we fit within the max_width:

    loop {
        let (prev_glyph, last_glyph) = match row.glyphs.as_mut_slice() {
            [.., prev, last] => (Some(prev), last),
            [.., last] => (None, last),
            _ => {
                unreachable!("We've already explicitly handled the empty row");
            }
        };

        let section = &job.sections[last_glyph.section_index as usize];
        let extra_letter_spacing = section.format.extra_letter_spacing;
        let font = fonts.font(&section.format.font_id);

        if let Some(prev_glyph) = prev_glyph {
            let prev_glyph_id = font.font_impl_and_glyph_info(prev_glyph.chr).1.id;

            // Undo kerning with previous glyph:
            let (font_impl, glyph_info) = font.font_impl_and_glyph_info(last_glyph.chr);
            last_glyph.pos.x -= extra_letter_spacing;
            if let Some(font_impl) = font_impl {
                last_glyph.pos.x -= font_impl.pair_kerning(prev_glyph_id, glyph_info.id);
            }

            // Replace the glyph:
            last_glyph.chr = overflow_character;
            let (font_impl, glyph_info) = font.font_impl_and_glyph_info(last_glyph.chr);
            last_glyph.advance_width = glyph_info.advance_width;
            last_glyph.font_impl_ascent = font_impl.map_or(0.0, |f| f.ascent());
            last_glyph.font_impl_height = font_impl.map_or(0.0, |f| f.row_height());
            last_glyph.uv_rect = glyph_info.uv_rect;

            // Reapply kerning:
            last_glyph.pos.x += extra_letter_spacing;
            if let Some(font_impl) = font_impl {
                last_glyph.pos.x += font_impl.pair_kerning(prev_glyph_id, glyph_info.id);
            }

            // Check if we're within width budget:
            if row_width(row) <= job.effective_wrap_width() || row.glyphs.len() == 1 {
                return; // We are done
            }

            // We didn't fit - pop the last glyph and try again.
            row.glyphs.pop();
        } else {
            // Just replace and be done with it.
            last_glyph.chr = overflow_character;
            let (font_impl, glyph_info) = font.font_impl_and_glyph_info(last_glyph.chr);
            last_glyph.advance_width = glyph_info.advance_width;
            last_glyph.font_impl_ascent = font_impl.map_or(0.0, |f| f.ascent());
            last_glyph.font_impl_height = font_impl.map_or(0.0, |f| f.row_height());
            last_glyph.uv_rect = glyph_info.uv_rect;
            return;
        }
    }
}

/// Horizontally aligned the text on a row.
///
/// Ignores the Y coordinate.
fn halign_and_justify_row(
    point_scale: PointScale,
    row: &mut Row,
    halign: Align,
    wrap_width: f32,
    justify: bool,
) {
    if row.glyphs.is_empty() {
        return;
    }

    let num_leading_spaces = row
        .glyphs
        .iter()
        .take_while(|glyph| glyph.chr.is_whitespace())
        .count();

    let glyph_range = if num_leading_spaces == row.glyphs.len() {
        // There is only whitespace
        (0, row.glyphs.len())
    } else {
        let num_trailing_spaces = row
            .glyphs
            .iter()
            .rev()
            .take_while(|glyph| glyph.chr.is_whitespace())
            .count();

        (num_leading_spaces, row.glyphs.len() - num_trailing_spaces)
    };
    let num_glyphs_in_range = glyph_range.1 - glyph_range.0;
    assert!(num_glyphs_in_range > 0);

    // RustCord: with right-to-left text the row's first and last characters
    // needn't be at its ends (and it isn't justified).
    let bidi = row.glyphs.iter().any(Glyph::is_rtl);
    let justify = justify && !bidi;
    let (original_min_x, original_max_x) = if bidi {
        row.glyphs[glyph_range.0..glyph_range.1]
            .iter()
            .map(Glyph::logical_rect)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), r| (min.min(r.min.x), max.max(r.max.x)))
    } else {
        (
            row.glyphs[glyph_range.0].logical_rect().min.x,
            row.glyphs[glyph_range.1 - 1].logical_rect().max.x,
        )
    };
    let original_width = original_max_x - original_min_x;

    let target_width = if justify && num_glyphs_in_range > 1 {
        wrap_width
    } else {
        original_width
    };

    let (target_min_x, target_max_x) = match halign {
        Align::LEFT => (0.0, target_width),
        Align::Center => (-target_width / 2.0, target_width / 2.0),
        Align::RIGHT => (-target_width, 0.0),
    };

    let num_spaces_in_range = row.glyphs[glyph_range.0..glyph_range.1]
        .iter()
        .filter(|glyph| glyph.chr.is_whitespace())
        .count();

    let mut extra_x_per_glyph = if num_glyphs_in_range == 1 {
        0.0
    } else {
        (target_width - original_width) / (num_glyphs_in_range as f32 - 1.0)
    };
    extra_x_per_glyph = extra_x_per_glyph.at_least(0.0); // Don't contract

    let mut extra_x_per_space = 0.0;
    if 0 < num_spaces_in_range && num_spaces_in_range < num_glyphs_in_range {
        // Add an integral number of pixels between each glyph,
        // and add the balance to the spaces:

        extra_x_per_glyph = point_scale.floor_to_pixel(extra_x_per_glyph);

        extra_x_per_space = (target_width
            - original_width
            - extra_x_per_glyph * (num_glyphs_in_range as f32 - 1.0))
            / (num_spaces_in_range as f32);
    }

    let mut translate_x = target_min_x - original_min_x - extra_x_per_glyph * glyph_range.0 as f32;

    for glyph in &mut row.glyphs {
        glyph.pos.x += translate_x;
        glyph.pos.x = point_scale.round_to_pixel(glyph.pos.x);
        translate_x += extra_x_per_glyph;
        if glyph.chr.is_whitespace() {
            translate_x += extra_x_per_space;
        }
    }

    // Note we ignore the leading/trailing whitespace here!
    row.rect.min.x = target_min_x;
    row.rect.max.x = target_max_x;
}

/// Calculate the Y positions and tessellate the text.
fn galley_from_rows(
    point_scale: PointScale,
    job: Arc<LayoutJob>,
    mut rows: Vec<Row>,
    elided: bool,
) -> Galley {
    let mut first_row_min_height = job.first_row_min_height;
    let mut cursor_y = 0.0;
    let mut min_x: f32 = 0.0;
    let mut max_x: f32 = 0.0;
    for row in &mut rows {
        let mut max_row_height = first_row_min_height.max(row.rect.height());
        first_row_min_height = 0.0;
        for glyph in &row.glyphs {
            max_row_height = max_row_height.max(glyph.line_height);
        }
        max_row_height = point_scale.round_to_pixel(max_row_height);

        // Now position each glyph vertically:
        for glyph in &mut row.glyphs {
            let format = &job.sections[glyph.section_index as usize].format;

            glyph.pos.y = cursor_y
                + glyph.font_impl_ascent

                // Apply valign to the different in height of the entire row, and the height of this `Font`:
                + format.valign.to_factor() * (max_row_height - glyph.line_height)

                // When mixing different `FontImpl` (e.g. latin and emojis),
                // we always center the difference:
                + 0.5 * (glyph.font_height - glyph.font_impl_height);

            glyph.pos.y = point_scale.round_to_pixel(glyph.pos.y);
        }

        row.rect.min.y = cursor_y;
        row.rect.max.y = cursor_y + max_row_height;

        min_x = min_x.min(row.rect.min.x);
        max_x = max_x.max(row.rect.max.x);
        cursor_y += max_row_height;
        cursor_y = point_scale.round_to_pixel(cursor_y);
    }

    let format_summary = format_summary(&job);

    let mut mesh_bounds = Rect::NOTHING;
    let mut num_vertices = 0;
    let mut num_indices = 0;

    for row in &mut rows {
        row.visuals = tessellate_row(point_scale, &job, &format_summary, row);
        mesh_bounds = mesh_bounds.union(row.visuals.mesh_bounds);
        num_vertices += row.visuals.mesh.vertices.len();
        num_indices += row.visuals.mesh.indices.len();
    }

    let mut rect = Rect::from_min_max(pos2(min_x, 0.0), pos2(max_x, cursor_y));

    if job.round_output_size_to_nearest_ui_point {
        let did_exceed_wrap_width_by_a_lot = rect.width() > job.wrap.max_width + 1.0;

        // We round the size to whole ui points here (not pixels!) so that the egui layout code
        // can have the advantage of working in integer units, avoiding rounding errors.
        rect.min = rect.min.round();
        rect.max = rect.max.round();

        if did_exceed_wrap_width_by_a_lot {
            // If the user picked a too aggressive wrap width (e.g. more narrow than any individual glyph),
            // we should let the user know by reporting that our width is wider than the wrap width.
        } else {
            // Make sure we don't report being wider than the wrap width the user picked:
            rect.max.x = rect.max.x.at_most(rect.min.x + job.wrap.max_width).floor();
        }
    }

    Galley {
        job,
        rows,
        elided,
        rect,
        mesh_bounds,
        num_vertices,
        num_indices,
        pixels_per_point: point_scale.pixels_per_point,
    }
}

#[derive(Default)]
struct FormatSummary {
    any_background: bool,
    any_underline: bool,
    any_strikethrough: bool,
}

fn format_summary(job: &LayoutJob) -> FormatSummary {
    let mut format_summary = FormatSummary::default();
    for section in &job.sections {
        format_summary.any_background |= section.format.background != Color32::TRANSPARENT;
        format_summary.any_underline |= section.format.underline != Stroke::NONE;
        format_summary.any_strikethrough |= section.format.strikethrough != Stroke::NONE;
    }
    format_summary
}

fn tessellate_row(
    point_scale: PointScale,
    job: &LayoutJob,
    format_summary: &FormatSummary,
    row: &Row,
) -> RowVisuals {
    if row.glyphs.is_empty() {
        return Default::default();
    }

    let mut mesh = Mesh::default();

    mesh.reserve_triangles(row.glyphs.len() * 2);
    mesh.reserve_vertices(row.glyphs.len() * 4);

    // RustCord: backgrounds and lines go across the row in visual order.
    let visual;
    let glyphs = if (format_summary.any_background || format_summary.any_underline || format_summary.any_strikethrough)
        && row.glyphs.iter().any(Glyph::is_rtl)
    {
        visual = {
            let mut glyphs = row.glyphs.clone();
            glyphs.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x).then(a.max_x().total_cmp(&b.max_x())));
            glyphs
        };
        &visual
    } else {
        &row.glyphs
    };

    if format_summary.any_background {
        add_row_backgrounds(job, glyphs, &mut mesh);
    }

    let glyph_index_start = mesh.indices.len();
    let glyph_vertex_start = mesh.vertices.len();
    tessellate_glyphs(point_scale, job, row, &mut mesh);
    let glyph_vertex_end = mesh.vertices.len();

    if format_summary.any_underline {
        add_row_hline(point_scale, glyphs, &mut mesh, |glyph| {
            let format = &job.sections[glyph.section_index as usize].format;
            let stroke = format.underline;
            // RustCord: just under the baseline, on whole pixels, where a
            // browser draws it (egui put it at the bottom of the line box).
            let half_pixel = 0.5 / point_scale.pixels_per_point();
            let y = glyph.logical_rect().top() + glyph.font_ascent + (glyph.font_height * 0.07).max(1.0);
            let y = point_scale.round_to_pixel(y - half_pixel) + half_pixel;
            (stroke, y)
        });
    }

    if format_summary.any_strikethrough {
        add_row_hline(point_scale, glyphs, &mut mesh, |glyph| {
            let format = &job.sections[glyph.section_index as usize].format;
            let stroke = format.strikethrough;
            let y = glyph.logical_rect().center().y;
            (stroke, y)
        });
    }

    let mesh_bounds = mesh.calc_bounds();

    RowVisuals {
        mesh,
        mesh_bounds,
        glyph_index_start,
        glyph_vertex_range: glyph_vertex_start..glyph_vertex_end,
    }
}

/// Create background for glyphs that have them.
/// Creates as few rectangular regions as possible.
fn add_row_backgrounds(job: &LayoutJob, glyphs: &[Glyph], mesh: &mut Mesh) {
    if glyphs.is_empty() {
        return;
    }

    let mut end_run = |start: Option<(Color32, Rect)>, stop_x: f32| {
        if let Some((color, start_rect)) = start {
            let rect = Rect::from_min_max(start_rect.left_top(), pos2(stop_x, start_rect.bottom()));
            let rect = rect.expand(1.0); // looks better
            mesh.add_colored_rect(rect, color);
        }
    };

    let mut run_start = None;
    let mut last_rect = Rect::NAN;

    for glyph in glyphs {
        let format = &job.sections[glyph.section_index as usize].format;
        let color = format.background;
        let rect = glyph.logical_rect();

        if color == Color32::TRANSPARENT {
            end_run(run_start.take(), last_rect.right());
        } else if let Some((existing_color, start)) = run_start {
            if existing_color == color
                && start.top() == rect.top()
                && start.bottom() == rect.bottom()
            {
                // continue the same background rectangle
            } else {
                end_run(run_start.take(), last_rect.right());
                run_start = Some((color, rect));
            }
        } else {
            run_start = Some((color, rect));
        }

        last_rect = rect;
    }

    end_run(run_start.take(), last_rect.right());
}

fn tessellate_glyphs(point_scale: PointScale, job: &LayoutJob, row: &Row, mesh: &mut Mesh) {
    for glyph in &row.glyphs {
        let uv_rect = glyph.uv_rect;
        if !uv_rect.is_nothing() {
            let mut left_top = glyph.pos + uv_rect.offset;
            left_top.x = point_scale.round_to_pixel(left_top.x);
            left_top.y = point_scale.round_to_pixel(left_top.y);

            let rect = Rect::from_min_max(left_top, left_top + uv_rect.size);
            // RustCord: a negative v marks a glyph the shader draws without
            // LCD antialiasing (it takes the absolute value).
            let v_sign = if uv_rect.gray { -1.0 } else { 1.0 };
            let uv = Rect::from_min_max(
                pos2(uv_rect.min[0] as f32, v_sign * uv_rect.min[1] as f32),
                pos2(uv_rect.max[0] as f32, v_sign * uv_rect.max[1] as f32),
            );

            let format = &job.sections[glyph.section_index as usize].format;

            let color = format.color;

            if format.italics {
                let idx = mesh.vertices.len() as u32;
                mesh.add_triangle(idx, idx + 1, idx + 2);
                mesh.add_triangle(idx + 2, idx + 1, idx + 3);

                let top_offset = rect.height() * 0.25 * Vec2::X;

                mesh.vertices.push(Vertex::new(rect.left_top() + top_offset, uv.left_top(), color));
                mesh.vertices.push(Vertex::new(rect.right_top() + top_offset, uv.right_top(), color));
                mesh.vertices.push(Vertex::new(rect.left_bottom(), uv.left_bottom(), color));
                mesh.vertices.push(Vertex::new(rect.right_bottom(), uv.right_bottom(), color));
            } else {
                mesh.add_rect_with_uv(rect, uv, color);
            }
        }
    }
}

/// Add a horizontal line over a row of glyphs with a stroke and y decided by a callback.
fn add_row_hline(
    point_scale: PointScale,
    glyphs: &[Glyph],
    mesh: &mut Mesh,
    stroke_and_y: impl Fn(&Glyph) -> (Stroke, f32),
) {
    let mut end_line = |start: Option<(Stroke, Pos2)>, stop_x: f32| {
        if let Some((stroke, start)) = start {
            add_hline(point_scale, [start, pos2(stop_x, start.y)], stroke, mesh);
        }
    };

    let mut line_start = None;
    let mut last_right_x = f32::NAN;

    for glyph in glyphs {
        let (stroke, y) = stroke_and_y(glyph);

        if stroke == Stroke::NONE {
            end_line(line_start.take(), last_right_x);
        } else if let Some((existing_stroke, start)) = line_start {
            if existing_stroke == stroke && start.y == y {
                // continue the same line
            } else {
                end_line(line_start.take(), last_right_x);
                line_start = Some((stroke, pos2(glyph.pos.x, y)));
            }
        } else {
            line_start = Some((stroke, pos2(glyph.pos.x, y)));
        }

        last_right_x = glyph.max_x();
    }

    end_line(line_start.take(), last_right_x);
}

fn add_hline(point_scale: PointScale, [start, stop]: [Pos2; 2], stroke: Stroke, mesh: &mut Mesh) {
    let antialiased = true;

    if antialiased {
        let mut path = crate::tessellator::Path::default(); // TODO(emilk): reuse this to avoid re-allocations.
        path.add_line_segment([start, stop]);
        let feathering = 1.0 / point_scale.pixels_per_point();
        path.stroke_open(feathering, &PathStroke::from(stroke), mesh);
    } else {
        // Thin lines often lost, so this is a bad idea

        assert_eq!(start.y, stop.y);

        let min_y = point_scale.round_to_pixel(start.y - 0.5 * stroke.width);
        let max_y = point_scale.round_to_pixel(min_y + stroke.width);

        let rect = Rect::from_min_max(
            pos2(point_scale.round_to_pixel(start.x), min_y),
            pos2(point_scale.round_to_pixel(stop.x), max_y),
        );

        mesh.add_colored_rect(rect, stroke.color);
    }
}

// ----------------------------------------------------------------------------

/// Keeps track of good places to break a long row of text.
/// Will focus primarily on spaces, secondarily on things like `-`
#[derive(Clone, Copy, Default)]
struct RowBreakCandidates {
    /// Breaking at ` ` or other whitespace
    /// is always the primary candidate.
    space: Option<usize>,

    /// Logograms (single character representing a whole word) or kana (Japanese hiragana and katakana) are good candidates for line break.
    cjk: Option<usize>,

    /// Breaking anywhere before a CJK character is acceptable too.
    pre_cjk: Option<usize>,

    /// Breaking at a dash is a super-
    /// good idea.
    dash: Option<usize>,

    /// This is nicer for things like URLs, e.g. www.
    /// example.com.
    punctuation: Option<usize>,

    /// Breaking after just random character is some
    /// times necessary.
    any: Option<usize>,
}

impl RowBreakCandidates {
    fn add(&mut self, index: usize, glyphs: &[Glyph]) {
        let chr = glyphs[0].chr;
        const NON_BREAKING_SPACE: char = '\u{A0}';
        if chr.is_whitespace() && chr != NON_BREAKING_SPACE {
            self.space = Some(index);
        } else if is_cjk(chr) && (glyphs.len() == 1 || is_cjk_break_allowed(glyphs[1].chr)) {
            self.cjk = Some(index);
        } else if chr == '-' {
            self.dash = Some(index);
        } else if chr.is_ascii_punctuation() {
            self.punctuation = Some(index);
        } else if glyphs.len() > 1 && is_cjk(glyphs[1].chr) {
            self.pre_cjk = Some(index);
        }
        self.any = Some(index);
    }

    fn word_boundary(&self) -> Option<usize> {
        [self.space, self.cjk, self.pre_cjk]
            .into_iter()
            .max()
            .flatten()
    }

    fn has_good_candidate(&self, break_anywhere: bool) -> bool {
        if break_anywhere {
            self.any.is_some()
        } else {
            self.word_boundary().is_some()
        }
    }

    fn get(&self, break_anywhere: bool) -> Option<usize> {
        if break_anywhere {
            self.any
        } else {
            self.word_boundary()
                .or(self.dash)
                .or(self.punctuation)
                .or(self.any)
        }
    }

    fn forget_before_idx(&mut self, index: usize) {
        let Self {
            space,
            cjk,
            pre_cjk,
            dash,
            punctuation,
            any,
        } = self;
        if space.map_or(false, |s| s < index) {
            *space = None;
        }
        if cjk.map_or(false, |s| s < index) {
            *cjk = None;
        }
        if pre_cjk.map_or(false, |s| s < index) {
            *pre_cjk = None;
        }
        if dash.map_or(false, |s| s < index) {
            *dash = None;
        }
        if punctuation.map_or(false, |s| s < index) {
            *punctuation = None;
        }
        if any.map_or(false, |s| s < index) {
            *any = None;
        }
    }
}

#[inline]
fn is_cjk_ideograph(c: char) -> bool {
    ('\u{4E00}' <= c && c <= '\u{9FFF}')
        || ('\u{3400}' <= c && c <= '\u{4DBF}')
        || ('\u{2B740}' <= c && c <= '\u{2B81F}')
}

#[inline]
fn is_kana(c: char) -> bool {
    ('\u{3040}' <= c && c <= '\u{309F}') // Hiragana block
        || ('\u{30A0}' <= c && c <= '\u{30FF}') // Katakana block
}

#[inline]
fn is_cjk(c: char) -> bool {
    // TODO(bigfarts): Add support for Korean Hangul.
    is_cjk_ideograph(c) || is_kana(c)
}

#[inline]
fn is_cjk_break_allowed(c: char) -> bool {
    // See: https://en.wikipedia.org/wiki/Line_breaking_rules_in_East_Asian_languages#Characters_not_permitted_on_the_start_of_a_line.
    !")]｝〕〉》」』】〙〗〟'\"｠»ヽヾーァィゥェォッャュョヮヵヶぁぃぅぇぉっゃゅょゎゕゖㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ々〻‐゠–〜?!‼⁇⁈⁉・、:;,。.".contains(c)
}

// ----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{super::*, *};

    fn paragraph_job(text: &str, bidi: BidiMode, width: f32) -> Galley {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut job = LayoutJob::single_section(text.into(), TextFormat::default());
        job.bidi = bidi;
        job.wrap.max_width = width;
        layout(&mut fonts, job.into())
    }

    #[test]
    fn plaintext_paragraphs() {
        let galley = paragraph_job("مرحبا RustCord.\nHello مرحبا.", BidiMode::Plaintext, 400.0);
        let [arabic, english] = &galley.rows[..] else { panic!() };
        assert!(arabic.paragraph_rtl);
        assert_eq!(arabic.rect.left(), 0.0);
        assert_eq!(arabic.glyphs.last().unwrap().pos.x, 0.0);
        assert!(arabic.glyphs[6].pos.x < arabic.glyphs[7].pos.x);
        assert!(!english.paragraph_rtl);
        let usual = paragraph_job("Hello مرحبا.", BidiMode::default(), 400.0);
        assert_eq!(english.glyphs.iter().map(|g| g.pos.x).collect::<Vec<_>>(),
                   usual.rows[0].glyphs.iter().map(|g| g.pos.x).collect::<Vec<_>>());
        let fixed = paragraph_job("مرحبا RustCord.", LayoutJob::default().bidi, 400.0);
        assert!(!fixed.rows[0].paragraph_rtl);
        assert_eq!(fixed.rows[0].glyphs.last().unwrap().bidi_level, 0);
    }

    #[test]
    fn plaintext_start_and_caret() {
        let galley = paragraph_job("שלום\nHello", BidiMode::Start, 240.0);
        let row = &galley.rows[0];
        assert!((row.rect.right() - 240.0).abs() <= 0.5);
        assert_eq!(galley.rows[1].rect.left(), 0.0);
        for col in 0..=row.glyphs.len() {
            assert_eq!(row.char_at(row.x_offset(col)), col);
        }
    }

    #[test]
    fn plaintext_looks_past_mentions_and_pictures() {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut job = LayoutJob::default();
        job.bidi = BidiMode::Plaintext;
        job.append("@Alice", 0.0, TextFormat { isolate: true, ..Default::default() });
        job.append("<:wave:123>", 0.0, TextFormat { picture: 18.0, ..Default::default() });
        job.append(" שלום!", 0.0, TextFormat::default());
        let galley = layout(&mut fonts, job.into());
        let row = &galley.rows[0];
        assert!(row.paragraph_rtl);
        assert_eq!(row.glyphs.len(), galley.text().chars().count());
        assert!(row.glyphs[0].pos.x < row.glyphs[1].pos.x);
        assert!(row.glyphs[6].pos.x < row.glyphs[0].pos.x);
        assert_eq!(row.glyphs.last().unwrap().pos.x, 0.0);
    }

    #[test]
    fn wrapped_plaintext_keeps_its_base() {
        let galley = paragraph_job("אב abc abc abc abc abc abc abc abc abc abc abc", BidiMode::Start, 60.0);
        assert!(galley.rows.len() > 1);
        assert!(galley.rows.iter().all(|r| r.paragraph_rtl));
        assert!(galley.rows.iter().skip(1).any(|r| r.glyphs.last().is_some_and(|g| g.chr == ' ' && g.bidi_level == 1)));
    }

    #[test]
    fn test_zero_max_width() {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut layout_job = LayoutJob::single_section("W".into(), TextFormat::default());
        layout_job.wrap.max_width = 0.0;
        let galley = layout(&mut fonts, layout_job.into());
        assert_eq!(galley.rows.len(), 1);
    }

    #[test]
    fn test_truncate_with_newline() {
        // No matter where we wrap, we should be appending the newline character.

        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let text_format = TextFormat {
            font_id: FontId::monospace(12.0),
            ..Default::default()
        };

        for text in ["Hello\nworld", "\nfoo"] {
            for break_anywhere in [false, true] {
                for max_width in [0.0, 5.0, 10.0, 20.0, f32::INFINITY] {
                    let mut layout_job =
                        LayoutJob::single_section(text.into(), text_format.clone());
                    layout_job.wrap.max_width = max_width;
                    layout_job.wrap.max_rows = 1;
                    layout_job.wrap.break_anywhere = break_anywhere;

                    let galley = layout(&mut fonts, layout_job.into());

                    assert!(galley.elided);
                    assert_eq!(galley.rows.len(), 1);
                    let row_text = galley.rows[0].text();
                    assert!(
                        row_text.ends_with('…'),
                        "Expected row to end with `…`, got {row_text:?} when line-breaking the text {text:?} with max_width {max_width} and break_anywhere {break_anywhere}.",
                    );
                }
            }
        }

        {
            let mut layout_job = LayoutJob::single_section("Hello\nworld".into(), text_format);
            layout_job.wrap.max_width = 50.0;
            layout_job.wrap.max_rows = 1;
            layout_job.wrap.break_anywhere = false;

            let galley = layout(&mut fonts, layout_job.into());

            assert!(galley.elided);
            assert_eq!(galley.rows.len(), 1);
            let row_text = galley.rows[0].text();
            assert_eq!(row_text, "Hello…");
        }
    }

    #[test]
    fn test_cjk() {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut layout_job = LayoutJob::single_section(
            "日本語とEnglishの混在した文章".into(),
            TextFormat::default(),
        );
        layout_job.wrap.max_width = 90.0;
        let galley = layout(&mut fonts, layout_job.into());
        assert_eq!(
            galley.rows.iter().map(|row| row.text()).collect::<Vec<_>>(),
            vec!["日本語と", "Englishの混在", "した文章"]
        );
    }

    #[test]
    fn test_pre_cjk() {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut layout_job = LayoutJob::single_section(
            "日本語とEnglishの混在した文章".into(),
            TextFormat::default(),
        );
        layout_job.wrap.max_width = 110.0;
        let galley = layout(&mut fonts, layout_job.into());
        assert_eq!(
            galley.rows.iter().map(|row| row.text()).collect::<Vec<_>>(),
            vec!["日本語とEnglish", "の混在した文章"]
        );
    }

    #[test]
    fn test_truncate_width() {
        let mut fonts = FontsImpl::new(1.0, 1024, FontDefinitions::default());
        let mut layout_job =
            LayoutJob::single_section("# DNA\nMore text".into(), TextFormat::default());
        layout_job.wrap.max_width = f32::INFINITY;
        layout_job.wrap.max_rows = 1;
        let galley = layout(&mut fonts, layout_job.into());
        assert!(galley.elided);
        assert_eq!(
            galley.rows.iter().map(|row| row.text()).collect::<Vec<_>>(),
            vec!["# DNA…"]
        );
        let row = &galley.rows[0];
        assert_eq!(row.rect.max.x, row.glyphs.last().unwrap().max_x());
    }

    /// Every bracket Unicode gives a mirror image is drawn as its other half,
    /// and the table is in the order `mirror` searches it in.
    #[test]
    fn unicode_brackets_are_mirrored() {
        for pair in MIRRORED.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{:?} is out of order", pair[1]);
        }
        for &(from, to) in &MIRRORED {
            assert_eq!(mirror(from), Some(to), "{from}");
            assert_eq!(mirror(to), Some(from), "{to}");
        }
        assert_eq!(mirror('「'), Some('」'));
        assert_eq!(mirror('（'), Some('）'));
        assert_eq!(mirror('a'), None);
        assert_eq!(mirror(' '), None);
    }
}
