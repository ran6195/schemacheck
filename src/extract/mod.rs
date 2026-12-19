//! HTML and JSON-LD extraction layer.

pub mod jsonld;
pub mod llms_txt;
pub mod page_facts;

use scraper::Html;

use crate::model::{ExtractedJsonLd, PageDocument, PageFacts};

/// Combined structured extraction output for a single page.
#[derive(Debug, Clone)]
pub struct ExtractedPage {
    pub jsonld: ExtractedJsonLd,
    pub facts: PageFacts,
}

/// Parses the HTML document once and extracts both JSON-LD blocks/nodes and visible HTML facts.
pub fn extract_page(page: &PageDocument) -> ExtractedPage {
    let document = Html::parse_document(&page.html);
    let jsonld = jsonld::extract_jsonld(&document);
    let facts = page_facts::extract_page_facts(&document);
    ExtractedPage { jsonld, facts }
}
