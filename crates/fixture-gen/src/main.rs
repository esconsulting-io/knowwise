//! Regenerate `fixtures/corpus`. The committed files are the output of this program.
//!
//! `cargo run -p fixture-gen -- fixtures/corpus`

use std::io::Write;
use std::path::{Path, PathBuf};

use cfb::CompoundFile;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

/// Files only this generator writes. A non-empty directory is replaced only
/// when it already holds them, so a mistyped path is never deleted.
const MARKERS: &[&str] = &["agreement.pdf", "contract.docx", "deck.pptx", "guide.md"];

fn main() {
    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: fixture-gen <output-dir>   (the committed corpus is fixtures/corpus)");
        std::process::exit(2);
    };
    let out = PathBuf::from(arg);
    if out.exists() {
        let empty = std::fs::read_dir(&out)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        let ours = MARKERS.iter().all(|name| out.join(name).is_file());
        if !empty && !ours {
            eprintln!(
                "refusing to replace {}: it is not empty and is not a generated corpus",
                out.display()
            );
            std::process::exit(2);
        }
        std::fs::remove_dir_all(&out).unwrap();
    }
    std::fs::create_dir_all(&out).unwrap();
    write(out.join("agreement.pdf"), &agreement_pdf());
    write(out.join("mislabeled.txt"), &tiny_pdf("MISLABELED_PDF_TEXT"));
    write(out.join("broken.pdf"), b"%PDF-1.4\nnot a real pdf\n");
    write(out.join("contract.docx"), &contract_docx());
    write(out.join("deck.pptx"), &deck_pptx());
    write(out.join("sheet.xlsx"), &sheet_xlsx());
    write(out.join("policy.html"), POLICY_HTML.as_bytes());
    write(out.join("mini.html"), MINI_HTML.as_bytes());
    write(out.join("report.doc"), REPORT_DOC_HTML.as_bytes());
    write(out.join("guide.md"), GUIDE_MD.as_bytes());
    write(
        out.join("readme.txt"),
        b"This readme mentions indemnification in plain text.\n",
    );
    write(
        out.join("data.csv"),
        b"name,note\nalpha,nothing\nbeta,csv indemnification row\n",
    );
    write(
        out.join("data.tsv"),
        b"name\tnote\none\ttsv indemnification cell\n",
    );
    write(
        out.join("unicode.txt"),
        "The café menu lists a ﬁscal year and a rocket 😀 launch.\ncafe\u{0301} is the combining form.\n".as_bytes(),
    );
    write(out.join("empty.txt"), b"");
    write(
        out.join("notes.rtf"),
        b"{\\rtf1 RTF_MARKER_SHOULD_NOT_INDEX}\n",
    );
    write(
        out.join("email.eml"),
        b"Subject: hello\n\nEMAIL_BODY_MARKER\n",
    );
    write(
        out.join("archive.zip"),
        &zip_bytes(&[("inner.txt", b"ARCHIVE_INNER_MARKER")]),
    );
    write(out.join("broken.docx"), b"PK\x03\x04this is not a zip");
    write(
        out.join("legacy.doc"),
        &cfb_with(&[("WordDocument", b"LEGACY_DOC_MARKER")]),
    );
    write(
        out.join("legacy.ppt"),
        &cfb_with(&[("PowerPoint Document", b"LEGACY_PPT_MARKER")]),
    );
    write(
        out.join("encrypted.docx"),
        &cfb_with(&[("EncryptedPackage", b"encrypted")]),
    );
    write(
        out.join("legacy.xls"),
        &cfb_with(&[("Workbook", b"XLS_CELL_MARKER")]),
    );
    write(out.join(".env"), b"DOTENV_SECRET_MARKER=1\n");
    write(out.join(".env.keep"), b"KEEPENV_MARKER=1\n");
    write(out.join("skip-me.txt"), b"SKIPME_MARKER\n");
    write(out.join("ignored-by-git.txt"), b"GITIGNORED_MARKER\n");
    std::fs::create_dir_all(out.join("node_modules/pkg")).unwrap();
    write(
        out.join("node_modules/pkg/secret.txt"),
        b"NODEMODULES_MARKER\n",
    );
    write(
        out.join("id_rsa"),
        b"-----BEGIN OPENSSH PRIVATE KEY-----\nIDRSA_SECRET_MARKER\n",
    );
    std::fs::create_dir_all(out.join("secrets")).unwrap();
    write(
        out.join("secrets/server.pem"),
        b"-----BEGIN CERTIFICATE-----\nPEM_SECRET_MARKER\n",
    );
    write(
        out.join("credentials-prod.json"),
        b"{\"token\":\"CREDENTIALS_SECRET_MARKER\"}\n",
    );
    write(
        out.join("secrets/notakey.key"),
        b"-----BEGIN PRIVATE KEY-----\nNOTAKEY_SECRET_MARKER\n",
    );
    write(
        out.join("Deck.key"),
        &zip_bytes(&[("Index/Document.iwa", b"KEYNOTE_BODY_TEXT")]),
    );
    std::fs::create_dir_all(out.join("Report.pages/Index")).unwrap();
    write(
        out.join("Report.pages/Index/Document.iwa"),
        b"PAGES_BODY_TEXT",
    );
    write(out.join(".gitignore"), b"ignored-by-git.txt\n");
    write(out.join(".knowwiseignore"), b"skip-me.txt\n!.env.keep\n");
    let link = out.join("link-to-readme.txt");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("readme.txt", &link).expect("create link-to-readme.txt");
    }
    #[cfg(not(unix))]
    {
        write(
            &link,
            b"This readme mentions indemnification in plain text.\n",
        );
    }
    println!("wrote {}", out.display());
}

fn write(path: impl AsRef<Path>, bytes: &[u8]) {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn agreement_pdf() -> Vec<u8> {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let page1 = stream("BT /F1 12 Tf 1 0 0 1 72 720 Tm (Master Services Agreement) Tj 1 0 0 1 72 680 Tm (Limitation of Liability.) Tj 1 0 0 1 72 640 Tm (The aggregate liability cap is one hundred dollars.) Tj ET");
    let page2 = stream("BT /F1 12 Tf 1 0 0 1 40 700 Tm (LEFT COLUMN indemnify the vendor.) Tj 1 0 0 1 330 700 Tm (RIGHT COLUMN indemnify the customer.) Tj ET");
    let image = image_object();
    let page3 = stream("q 180 0 0 180 72 400 cm /Im1 Do Q");
    let page4 = stream("BT /F1 12 Tf 1 0 0 1 72 700 Tm (Page four fiscal year clause.) Tj ET");
    let objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R 6 0 R 9 0 R 12 0 R] /Count 4 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        page1,
        font.into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 7 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        page2,
        // object 8 is unused; page 3 is object 9 so the kids array stays simple.
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 10 0 R /Resources << /XObject << /Im1 11 0 R >> >> >>".into(),
        page3,
        image,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 13 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        page4,
    ];
    // Fix the kids and object numbers after the vec is built. The comments above drifted.
    // Rebuild with explicit numbering instead.
    let _ = objs;
    let objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 6 0 R 8 0 R 11 0 R] /Count 4 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        stream("BT /F1 12 Tf 1 0 0 1 72 720 Tm (Master Services Agreement) Tj 1 0 0 1 72 680 Tm (Limitation of Liability.) Tj 1 0 0 1 72 640 Tm (The aggregate liability cap is one hundred dollars.) Tj ET"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 7 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        stream("BT /F1 12 Tf 1 0 0 1 40 700 Tm (LEFT COLUMN indemnify the vendor.) Tj 1 0 0 1 330 700 Tm (RIGHT COLUMN indemnify the customer.) Tj ET"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 9 0 R /Resources << /XObject << /Im1 10 0 R >> >> >>".to_string(),
        stream("q 180 0 0 180 72 400 cm /Im1 Do Q"),
        image_object(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 12 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        stream("BT /F1 12 Tf 1 0 0 1 72 700 Tm (Page four fiscal year clause.) Tj ET"),
    ];
    finish_pdf(&objects)
}

fn tiny_pdf(text: &str) -> Vec<u8> {
    let objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        stream(&format!("BT /F1 12 Tf 1 0 0 1 72 720 Tm ({text}) Tj ET")),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    ];
    finish_pdf(&objects)
}

fn stream(content: &str) -> String {
    let data = format!("{content}\n");
    format!("<< /Length {} >>\nstream\n{data}endstream", data.len())
}

fn image_object() -> String {
    let pixels = "@".repeat(64);
    format!(
        "<< /Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n{pixels}\nendstream",
        pixels.len()
    )
}

fn finish_pdf(objects: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{obj}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    let size = objects.len() + 1;
    out.extend(format!("xref\n0 {size}\n").as_bytes());
    out.extend(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

fn contract_docx() -> Vec<u8> {
    let document = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Master Services Agreement</w:t></w:r></w:p>
    <w:p><w:r><w:t>The indemnification clause survives termination.</w:t></w:r></w:p>
    <w:p>
      <w:r><w:lastRenderedPageBreak/><w:br w:type="page"/></w:r>
      <w:r><w:t>Second page limitation of liability.</w:t></w:r>
    </w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>TABLE_CELL_INDEMNITY</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Cap</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
    <w:p>
      <w:r><w:t xml:space="preserve">Visible </w:t></w:r>
      <w:del><w:r><w:delText>DELETION_MARKER_SHOULD_NOT_INDEX</w:delText></w:r></w:del>
      <w:ins><w:r><w:t>INSERTED_VISIBLE_TEXT</w:t></w:r></w:ins>
    </w:p>
  </w:body>
</w:document>
"#;
    let header = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>HEADER_VISIBLE_TEXT</w:t></w:r></w:p>
</w:hdr>"#;
    let footer = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>FOOTER_VISIBLE_TEXT</w:t></w:r></w:p>
</w:ftr>"#;
    let footnotes = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:t>FOOTNOTE_VISIBLE_TEXT</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
    let comments = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:comment w:id="1"><w:p><w:r><w:t>COMMENT_MARKER_SHOULD_NOT_INDEX</w:t></w:r></w:p></w:comment>
</w:comments>"#;
    let core = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>MSA Contract</dc:title>
</cp:coreProperties>"#;
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
    zip_bytes(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/header1.xml", header.as_bytes()),
        ("word/footer1.xml", footer.as_bytes()),
        ("word/footnotes.xml", footnotes.as_bytes()),
        ("word/comments.xml", comments.as_bytes()),
        ("docProps/core.xml", core.as_bytes()),
    ])
}

fn deck_pptx() -> Vec<u8> {
    let presentation = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rIdTitle"/>
    <p:sldId id="257" r:id="rIdBody"/>
  </p:sldIdLst>
</p:presentation>"#;
    let pres_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdTitle" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
  <Relationship Id="rIdBody" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
</Relationships>"#;
    let title_slide = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:spPr><a:xfrm><a:off x="100" y="2000000"/><a:ext cx="100" cy="100"/></a:xfrm></p:spPr>
      <p:txBody><a:p><a:r><a:t>LOWER_SHAPE_TEXT revenue grew</a:t></a:r></a:p></p:txBody>
    </p:sp>
    <p:sp>
      <p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
      <p:spPr><a:xfrm><a:off x="80" y="100000"/><a:ext cx="100" cy="100"/></a:xfrm></p:spPr>
      <p:txBody><a:p><a:r><a:t>TITLE_PLACEHOLDER_TEXT Quarterly Review</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;
    let body_slide = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:spPr><a:xfrm><a:off x="80" y="400000"/><a:ext cx="100" cy="100"/></a:xfrm></p:spPr>
      <p:txBody><a:p><a:r><a:t>SLIDE_TWO_BODY_TEXT</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;
    let body_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
</Relationships>"#;
    let notes = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:txBody><a:p><a:r><a:t>SLIDE_TWO_NOTES_HELLO</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:notes>"#;
    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
</Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#;
    zip_bytes(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("ppt/presentation.xml", presentation.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", pres_rels.as_bytes()),
        ("ppt/slides/slide2.xml", title_slide.as_bytes()),
        ("ppt/slides/slide1.xml", body_slide.as_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", body_rels.as_bytes()),
        ("ppt/notesSlides/notesSlide1.xml", notes.as_bytes()),
    ])
}

fn sheet_xlsx() -> Vec<u8> {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets/></workbook>"#;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row><c t="inlineStr"><is><t>XLSX_CELL_MARKER</t></is></c></row></sheetData>
</worksheet>"#;
    zip_bytes(&[
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(
                zip::DateTime::from_date_and_time(2020, 1, 1, 0, 0, 0).expect("date"),
            );
        for (name, bytes) in files {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    let mut bytes = cursor.into_inner();
    // zip records the host OS in the central directory. Force Unix so a
    // Windows regeneration matches the committed bytes.
    force_zip_host_unix(&mut bytes);
    bytes
}

fn force_zip_host_unix(bytes: &mut [u8]) {
    let Some(eocd) = bytes.windows(4).rposition(|w| w == *b"PK\x05\x06") else {
        return;
    };
    if eocd + 22 > bytes.len() {
        return;
    }
    let cd_off = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    let mut pos = cd_off;
    while pos + 46 <= bytes.len() && bytes[pos..pos + 4] == *b"PK\x01\x02" {
        bytes[pos + 5] = 3;
        let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
        let comment_len =
            u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
        pos += 46 + name_len + extra_len + comment_len;
    }
}

fn cfb_with(streams: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut comp = CompoundFile::create(&mut cursor).unwrap();
        for (name, bytes) in streams {
            let mut stream = comp.create_stream(*name).unwrap();
            stream.write_all(bytes).unwrap();
        }
    }
    cursor.into_inner()
}

const POLICY_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <title>Policy Manual</title>
  <style>.secret { color: red; } STYLE_MARKER</style>
  <script>var SCRIPT_MARKER = 1;</script>
</head>
<body>
  <h1>Policies</h1>
  <p>The indemnification clause is in the policy manual.</p>
  <div hidden>HIDDEN_MARKER</div>
  <p aria-hidden="true">ARIA_HIDDEN_MARKER</p>
  <ul><li>List item alpha</li></ul>
  <table>
    <tr><th>Term</th><th>Value</th></tr>
    <tr><td>Cap</td><td>forty</td></tr>
  </table>
</body>
</html>
"#;

const MINI_HTML: &str = r#"<html><head><title>Mini</title></head><body><p>MINIFIED_INDEMNIFY_TOKEN sits on one line.</p></body></html>"#;

const REPORT_DOC_HTML: &str = r#"<!DOCTYPE html>
<html><body><p>MISLABELED_HTML_DOC indemnification note.</p></body></html>
"#;

const GUIDE_MD: &str = r#"# Policies

## Liability

The markdown indemnification cap is forty dollars.
"#;
