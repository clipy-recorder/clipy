//! A generated document (SOP, guide, bug report) as a Word file, with the
//! recording's screenshots embedded, so it opens in Word, Pages, Google Docs
//! or Notion without the recording folder.
//!
//! The markdown comes from Clipy's generator, so it is a small, known subset:
//! headings, paragraphs, numbered and bulleted lists, bold, italic, inline
//! code, links and images on their own line. Anything else falls back to
//! plain paragraphs. Pure std plus `zip` and `pulldown-cmark`, so it is tested
//! without Tauri.

use anyhow::{Context, Result};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Widest an image may be on the page: 6 inches, in EMU.
const MAX_IMAGE_EMU: u64 = 6 * 914_400;
/// EMU per pixel at 96 DPI.
const EMU_PER_PX: u64 = 9_525;

struct Image {
    path: PathBuf,
    rel: String,
}

#[derive(Default)]
struct Inline {
    bold: u32,
    italic: u32,
    link: Option<String>,
}

struct Builder<'a> {
    body: String,
    paragraph: Option<String>,
    /// Paragraph properties for the paragraph being built.
    style: Option<&'static str>,
    indent: u32,
    prefix: Option<String>,
    inline: Inline,
    lists: Vec<Option<u64>>,
    in_code_block: bool,
    image_alt: Option<String>,
    /// The URL of the image whose alt text is being read.
    pending: Option<String>,
    images: Vec<Image>,
    links: Vec<(String, String)>,
    resolve: &'a dyn Fn(&str) -> Option<PathBuf>,
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML 1.0 forbids most control characters; Word refuses the file.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

impl<'a> Builder<'a> {
    fn open(&mut self, style: Option<&'static str>) {
        self.close();
        self.paragraph = Some(String::new());
        self.style = style;
        self.indent = self.lists.len() as u32;
        self.prefix = None;
    }

    fn ensure_open(&mut self) {
        if self.paragraph.is_none() {
            self.open(None);
        }
    }

    fn close(&mut self) {
        let Some(runs) = self.paragraph.take() else {
            return;
        };
        let mut props = String::new();
        if let Some(style) = self.style {
            props.push_str(&format!("<w:pStyle w:val=\"{style}\"/>"));
        }
        if self.indent > 0 {
            let left = 360 * self.indent;
            let hanging = if self.prefix.is_some() { 360 } else { 0 };
            if hanging > 0 {
                // The number's tab lands on the text's indent, not the next default stop.
                props.push_str(&format!(
                    "<w:tabs><w:tab w:val=\"left\" w:pos=\"{left}\"/></w:tabs>"
                ));
            }
            props.push_str(&format!(
                "<w:ind w:left=\"{left}\" w:hanging=\"{hanging}\"/>"
            ));
        }
        let mut xml = format!("<w:p><w:pPr>{props}</w:pPr>");
        if let Some(prefix) = self.prefix.take() {
            xml.push_str(&format!(
                "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                escape(&prefix)
            ));
        }
        xml.push_str(&runs);
        xml.push_str("</w:p>");
        self.body.push_str(&xml);
        self.style = None;
    }

    fn text(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        self.ensure_open();
        let mut props = String::new();
        if self.inline.bold > 0 {
            props.push_str("<w:b/>");
        }
        if self.inline.italic > 0 {
            props.push_str("<w:i/>");
        }
        if code || self.in_code_block {
            props.push_str("<w:rFonts w:ascii=\"Menlo\" w:hAnsi=\"Menlo\" w:cs=\"Consolas\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>");
        }
        if self.inline.link.is_some() {
            props.push_str("<w:color w:val=\"1F5BD6\"/><w:u w:val=\"single\"/>");
        }
        let run = format!(
            "<w:r><w:rPr>{props}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
            escape(text)
        );
        let paragraph = self.paragraph.as_mut().expect("opened above");
        match &self.inline.link {
            Some(rel) => {
                paragraph.push_str(&format!("<w:hyperlink r:id=\"{rel}\">{run}</w:hyperlink>"))
            }
            None => paragraph.push_str(&run),
        }
    }

    fn line_break(&mut self) {
        self.ensure_open();
        if let Some(p) = self.paragraph.as_mut() {
            p.push_str("<w:r><w:br/></w:r>");
        }
    }

    fn image(&mut self, url: &str, alt: &str) {
        let Some(path) = (self.resolve)(url) else {
            return;
        };
        let Ok((w, h)) = image::image_dimensions(&path) else {
            return;
        };
        if w == 0 || h == 0 {
            return;
        }
        let mut cx = u64::from(w) * EMU_PER_PX;
        let mut cy = u64::from(h) * EMU_PER_PX;
        if cx > MAX_IMAGE_EMU {
            cy = cy * MAX_IMAGE_EMU / cx;
            cx = MAX_IMAGE_EMU;
        }
        let index = self.images.len() + 1;
        let rel = format!("rIdImg{index}");
        // An image sits in its own paragraph, after whatever text came before.
        self.close();
        self.body.push_str(&format!(
            "<w:p><w:pPr><w:spacing w:before=\"120\" w:after=\"240\"/></w:pPr><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{index}\" name=\"Picture {index}\" descr=\"{alt}\"/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{index}\" name=\"image{index}.jpeg\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rel}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
            alt = escape(alt),
        ));
        self.images.push(Image { path, rel });
    }

    fn event(&mut self, event: Event<'_>) {
        if let Some(alt) = self.image_alt.as_mut() {
            match event {
                Event::End(TagEnd::Image) => {}
                Event::Text(text) | Event::Code(text) => {
                    alt.push_str(&text);
                    return;
                }
                _ => return,
            }
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => self.open(Some(match level {
                HeadingLevel::H1 => "Title",
                HeadingLevel::H2 => "Heading1",
                _ => "Heading2",
            })),
            Event::End(TagEnd::Heading(_)) => self.close(),
            Event::Start(Tag::Paragraph) => {
                // A loose list item wraps its text in a paragraph: keep the
                // item's own paragraph (and its number) instead of a blank one.
                let item_waiting =
                    self.prefix.is_some() && self.paragraph.as_deref().is_some_and(str::is_empty);
                if !item_waiting {
                    self.open(None);
                }
            }
            Event::End(TagEnd::Paragraph) => self.close(),
            Event::Start(Tag::List(start)) => {
                self.close();
                self.lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                self.close();
                self.lists.pop();
            }
            Event::Start(Tag::Item) => {
                self.open(Some("ListParagraph"));
                let prefix = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let label = format!("{n}.\t");
                        *n += 1;
                        label
                    }
                    _ => "\u{2022}\t".to_string(),
                };
                self.prefix = Some(prefix);
            }
            Event::End(TagEnd::Item) => self.close(),
            Event::Start(Tag::BlockQuote(_)) => {
                self.close();
                self.lists.push(None);
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.close();
                self.lists.pop();
            }
            Event::Start(Tag::CodeBlock(_)) => {
                self.open(None);
                self.in_code_block = true;
            }
            Event::End(TagEnd::CodeBlock) => {
                self.in_code_block = false;
                self.close();
            }
            Event::Start(Tag::Strong) => self.inline.bold += 1,
            Event::End(TagEnd::Strong) => self.inline.bold = self.inline.bold.saturating_sub(1),
            Event::Start(Tag::Emphasis) => self.inline.italic += 1,
            Event::End(TagEnd::Emphasis) => {
                self.inline.italic = self.inline.italic.saturating_sub(1)
            }
            Event::Start(Tag::Link { dest_url, .. }) if is_web_link(&dest_url) => {
                let rel = format!("rIdLink{}", self.links.len() + 1);
                self.links.push((rel.clone(), dest_url.to_string()));
                self.inline.link = Some(rel);
            }
            Event::End(TagEnd::Link) => self.inline.link = None,
            Event::Start(Tag::Image { dest_url, .. }) => {
                self.image_alt = Some(String::new());
                self.pending = Some(dest_url.to_string());
            }
            Event::End(TagEnd::Image) => {
                if let (Some(alt), Some(url)) = (self.image_alt.take(), self.pending.take()) {
                    self.image(&url, alt.trim());
                }
            }
            Event::Text(text) => {
                if self.in_code_block {
                    let mut lines = text.split('\n').peekable();
                    while let Some(line) = lines.next() {
                        self.text(line, true);
                        if lines.peek().is_some_and(|next| !next.is_empty()) {
                            self.line_break();
                        }
                    }
                } else {
                    self.text(&text, false);
                }
            }
            Event::Code(text) => self.text(&text, true),
            // Raw HTML is shown as the characters it is, never interpreted.
            Event::Html(text) | Event::InlineHtml(text) => self.text(&text, false),
            Event::SoftBreak => self.text(" ", false),
            Event::HardBreak => self.line_break(),
            Event::Rule => {
                self.close();
                self.body.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"CCCCCC\"/></w:pBdr></w:pPr></w:p>");
            }
            _ => {}
        }
    }
}

pub fn is_web_link(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Writes `markdown` as a .docx at `dest`. `resolve` maps an image URL from
/// the markdown to a JPEG on disk; anything it refuses is left out.
pub fn write_docx(
    markdown: &str,
    title: &str,
    resolve: &dyn Fn(&str) -> Option<PathBuf>,
    dest: &Path,
) -> Result<()> {
    let mut builder = Builder {
        body: String::new(),
        paragraph: None,
        style: None,
        indent: 0,
        prefix: None,
        inline: Inline::default(),
        lists: Vec::new(),
        in_code_block: false,
        image_alt: None,
        pending: None,
        images: Vec::new(),
        links: Vec::new(),
        resolve,
    };
    for event in Parser::new(markdown) {
        builder.event(event);
    }
    builder.close();

    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"><w:body>{}<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        builder.body
    );
    let mut rels = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rIdStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>");
    for (index, image) in builder.images.iter().enumerate() {
        rels.push_str(&format!(
            "<Relationship Id=\"{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/image{}.jpeg\"/>",
            image.rel,
            index + 1
        ));
    }
    for (rel, url) in &builder.links {
        rels.push_str(&format!(
            "<Relationship Id=\"{rel}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>",
            escape(url)
        ));
    }
    rels.push_str("</Relationships>");
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title><dc:creator>Clipy</dc:creator></cp:coreProperties>",
        escape(title)
    );

    let file = std::fs::File::create(dest).with_context(|| format!("create {}", dest.display()))?;
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut put = |name: &str, bytes: &[u8]| -> Result<()> {
        zip.start_file(name, options)?;
        zip.write_all(bytes)?;
        Ok(())
    };
    put("[Content_Types].xml", CONTENT_TYPES.as_bytes())?;
    put("_rels/.rels", ROOT_RELS.as_bytes())?;
    put("docProps/core.xml", core.as_bytes())?;
    put("word/document.xml", document.as_bytes())?;
    put("word/styles.xml", STYLES.as_bytes())?;
    put("word/_rels/document.xml.rels", rels.as_bytes())?;
    for (index, image) in builder.images.iter().enumerate() {
        let bytes =
            std::fs::read(&image.path).with_context(|| format!("read {}", image.path.display()))?;
        put(&format!("word/media/image{}.jpeg", index + 1), &bytes)?;
    }
    zip.finish()?.flush()?;
    Ok(())
}

const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>";

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>";

const STYLES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style><w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"240\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"40\"/><w:szCs w:val=\"40\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:spacing w:before=\"320\" w:after=\"120\"/><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"30\"/><w:szCs w:val=\"30\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Heading2\"><w:name w:val=\"heading 2\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:spacing w:before=\"240\" w:after=\"80\"/><w:outlineLvl w:val=\"1\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"25\"/><w:szCs w:val=\"25\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"80\"/></w:pPr></w:style></w:styles>";

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn read_entry(path: &Path, name: &str) -> String {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut out = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn writes_headings_lists_links_and_only_resolved_images() {
        let dir = tempfile::tempdir().unwrap();
        let frame = dir.path().join("frame.jpg");
        image::RgbImage::new(1920, 1080).save(&frame).unwrap();
        let dest = dir.path().join("out.docx");
        let markdown = "# Invite a teammate\n\n## Key Steps\n\n1. Open **Settings** & click `Invite`.\n2. Pick a role.\n\n![Invite button](frames/a.jpg)\n\n![Unknown](frames/b.jpg)\n\n- See [docs](https://clipy.online/docs)\n- Not a link: [x](javascript:alert(1))\n\n<script>alert(1)</script>\n";
        let resolve = |url: &str| (url == "frames/a.jpg").then(|| frame.clone());
        write_docx(markdown, "Invite <a> teammate", &resolve, &dest).unwrap();

        let doc = read_entry(&dest, "word/document.xml");
        assert!(doc.contains("<w:pStyle w:val=\"Title\"/>"));
        assert!(doc.contains("Invite a teammate"));
        assert!(doc.contains("<w:pStyle w:val=\"Heading1\"/>"));
        assert!(doc.contains(">1.\t<") && doc.contains(">2.\t<"));
        assert!(doc.contains("<w:b/>"));
        assert!(doc.contains("Settings"));
        assert!(doc.contains(" &amp; click "));
        assert!(doc.contains("w:ascii=\"Menlo\""));
        // 1920px is wider than the page: scaled to 6in, aspect kept.
        assert!(doc.contains("cx=\"5486400\" cy=\"3086100\""));
        assert_eq!(doc.matches("<w:drawing>").count(), 1);
        assert!(doc.contains("&lt;script&gt;"));
        assert!(!doc.contains("<script>"));
        let rels = read_entry(&dest, "word/_rels/document.xml.rels");
        assert!(rels.contains("Target=\"https://clipy.online/docs\""));
        assert!(!rels.contains("javascript"));
        assert!(rels.contains("media/image1.jpeg"));
        let core = read_entry(&dest, "docProps/core.xml");
        assert!(core.contains("Invite &lt;a&gt; teammate"));
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        assert!(archive.by_name("word/media/image1.jpeg").is_ok());
        assert!(archive.by_name("word/media/image2.jpeg").is_err());
    }

    #[test]
    fn loose_list_items_keep_their_number() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.docx");
        write_docx(
            "1. First\n\n   More about it.\n\n2. Second\n",
            "t",
            &|_| None,
            &dest,
        )
        .unwrap();
        let doc = read_entry(&dest, "word/document.xml");
        let first = doc.find(">1.\t<").unwrap();
        assert!(doc[first..].contains("First"));
        assert!(doc.find("First").unwrap() < doc.find("More about it.").unwrap());
        assert!(doc.contains(">2.\t<"));
    }
}
