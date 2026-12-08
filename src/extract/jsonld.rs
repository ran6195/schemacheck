//! Extraction and flattening of `<script type="application/ld+json">` blocks.

use std::collections::HashMap;
use std::sync::OnceLock;

use scraper::{Html, Selector};
use serde_json::Value;

use crate::model::{ExtractedJsonLd, JsonLdNode, RawJsonLdBlock};

fn script_selector() -> &'static Selector {
    static SEL: OnceLock<Selector> = OnceLock::new();
    SEL.get_or_init(|| Selector::parse("script[type]").expect("valid script selector"))
}

/// Extracts all JSON-LD script blocks, parses them, flattens `@graph`/arrays into nodes,
/// and indexes nodes by `@id`.
pub fn extract_jsonld(document: &Html) -> ExtractedJsonLd {
    let mut blocks = Vec::new();
    let mut nodes = Vec::new();
    let mut nodes_by_id: HashMap<String, Vec<usize>> = HashMap::new();

    let mut block_index = 0usize;
    for el in document.select(script_selector()) {
        let Some(script_type) = el.value().attr("type") else {
            continue;
        };
        let mime = script_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if mime != "application/ld+json" {
            continue;
        }

        let raw_json: String = el.text().collect::<Vec<_>>().join("");
        let trimmed = raw_json.trim();

        match serde_json::from_str::<Value>(trimmed) {
            Ok(parsed) => {
                flatten_value(block_index, &parsed, "$", None, true, &mut nodes);
                blocks.push(RawJsonLdBlock {
                    block_index,
                    raw_json: trimmed.to_string(),
                    parsed: Some(parsed),
                    parse_error: None,
                    error_line: None,
                    error_column: None,
                });
            }
            Err(err) => {
                blocks.push(RawJsonLdBlock {
                    block_index,
                    raw_json: trimmed.to_string(),
                    parsed: None,
                    parse_error: Some(err.to_string()),
                    error_line: Some(err.line()),
                    error_column: Some(err.column()),
                });
            }
        }

        block_index += 1;
    }

    for (idx, node) in nodes.iter().enumerate() {
        if let Some(id) = &node.id {
            nodes_by_id.entry(id.clone()).or_default().push(idx);
        }
    }

    ExtractedJsonLd {
        blocks,
        nodes,
        nodes_by_id,
    }
}

/// Flattens top-level objects, arrays, `@graph` containers, and nested typed entities into nodes.
///
/// When `is_root_item` is `true` (top-level block item or direct `@graph` entry), objects are
/// always emitted even if `@type` is missing so syntax rules can flag `JSONLD_TYPE_MISSING`.
/// Nested property objects are only emitted as nodes when they declare an explicit `@type`
/// (avoiding false positives on bare `{"@id": "..."}` references).
fn flatten_value(
    block_index: usize,
    value: &Value,
    path: &str,
    inherited_context: Option<&Value>,
    is_root_item: bool,
    nodes: &mut Vec<JsonLdNode>,
) {
    match value {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{idx}]");
                flatten_value(
                    block_index,
                    item,
                    &item_path,
                    inherited_context,
                    is_root_item,
                    nodes,
                );
            }
        }
        Value::Object(map) => {
            let effective_context = map
                .get("@context")
                .cloned()
                .or_else(|| inherited_context.cloned());

            let types = extract_types(map.get("@type"));
            let id = map
                .get("@id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            // Handle `@graph` container.
            if let Some(graph) = map.get("@graph") {
                if !types.is_empty() {
                    nodes.push(JsonLdNode {
                        block_index,
                        json_path: path.to_string(),
                        context: effective_context.clone(),
                        id,
                        types,
                        raw: value.clone(),
                    });
                }
                let graph_path = format!("{path}.@graph");
                flatten_value(
                    block_index,
                    graph,
                    &graph_path,
                    effective_context.as_ref(),
                    true,
                    nodes,
                );
                return;
            }

            let should_emit = is_root_item || !types.is_empty();
            if should_emit {
                nodes.push(JsonLdNode {
                    block_index,
                    json_path: path.to_string(),
                    context: effective_context.clone(),
                    id,
                    types,
                    raw: value.clone(),
                });
            }

            // Recurse into object properties to capture nested typed entities (e.g. `Offer`,
            // `BreadcrumbList`, `Organization`, `Question`, `Answer`).
            for (key, prop_val) in map {
                if key.starts_with('@') {
                    continue;
                }
                let prop_path = format!("{path}.{key}");
                match prop_val {
                    Value::Object(_) | Value::Array(_) => {
                        flatten_value(
                            block_index,
                            prop_val,
                            &prop_path,
                            effective_context.as_ref(),
                            false,
                            nodes,
                        );
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn extract_types(type_val: Option<&Value>) -> Vec<String> {
    match type_val {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t.to_string()]
            }
        }
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Strips optional `https://schema.org/`, `http://schema.org/`, or `schema:` prefixes
/// from a `@type` string for normalized comparison.
pub fn normalize_schema_type(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("https://schema.org/")
        .or_else(|| trimmed.strip_prefix("http://schema.org/"))
        .or_else(|| trimmed.strip_prefix("https://www.schema.org/"))
        .or_else(|| trimmed.strip_prefix("http://www.schema.org/"))
        .or_else(|| trimmed.strip_prefix("schema:"))
        .unwrap_or(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_graph_nested_entities_and_syntax_errors() {
        let html = r#"
        <html><head>
        <script type="application/ld+json">
        {
          "@context": "https://schema.org",
          "@graph": [
            {
              "@type": "Organization",
              "@id": "https://example.com/#org",
              "name": "Acme Srl"
            },
            {
              "@type": "WebPage",
              "@id": "https://example.com/#webpage",
              "publisher": { "@id": "https://example.com/#org" },
              "breadcrumb": {
                "@type": "BreadcrumbList",
                "itemListElement": []
              }
            }
          ]
        }
        </script>
        <script type="application/ld+json; charset=utf-8">
        { "broken": true, }
        </script>
        </head><body></body></html>
        "#;

        let doc = Html::parse_document(html);
        let extracted = extract_jsonld(&doc);

        assert_eq!(extracted.blocks.len(), 2);
        assert!(extracted.blocks[0].parsed.is_some());
        assert!(extracted.blocks[1].parse_error.is_some());
        assert!(extracted.blocks[1].error_line.is_some());

        // Organization + WebPage + nested BreadcrumbList (bare @id publisher ref NOT emitted as node)
        assert_eq!(extracted.nodes.len(), 3);
        assert!(extracted.nodes_by_id.contains_key("https://example.com/#org"));
        assert!(extracted.nodes_by_id.contains_key("https://example.com/#webpage"));
        assert_eq!(extracted.nodes[2].types, vec!["BreadcrumbList"]);
    }
}
