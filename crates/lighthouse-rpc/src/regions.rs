//! The regions of a unit as the wire has them, each a file of its own, and
//! where the answer for one lies in its host file.

use lighthouse_model::{slashed, ucm::Comment};
use lighthouse_plugin::{Region, Source, Unit};
use lighthouse_protocol::{self as wire, LineIndex, hash};

/// The directory, beside the host file, that the regions of it are named in.
const DIR: &str = ".lighthouse-snippets";

/// A host file and its regions in source order, each with the path it goes by.
pub(crate) struct Host<'a> {
    pub(crate) source: &'a Source<'a>,
    lines: LineIndex<'a>,
    pub(crate) regions: Vec<(String, &'a Region)>,
}

impl Host<'_> {
    /// The regions as the files of a request.
    pub(crate) fn file_refs(&self) -> impl Iterator<Item = wire::FileRef> {
        self.regions.iter().map(|(path, region)| wire::FileRef {
            path: path.clone(),
            digest: hash::sha256(&region.text),
            source_ast: false,
            region: Some(wire::Region {
                label: self.label(region),
                text: region.text.clone(),
                context: region.context.clone(),
            }),
        })
    }

    /// The fragment a provider gave for `region`, in the coordinates of the
    /// host file and as its own. A span that is none of the region's text is
    /// the provider's defect: `Err` says where.
    pub(crate) fn place(
        &self,
        region: &Region,
        mut fragment: wire::Fragment,
        mut comments: Vec<Comment>,
    ) -> Result<(wire::Fragment, Vec<Comment>), String> {
        let map = region.map(&self.lines)?;
        let label = self.label(region);
        let put = |what: &str, span: &mut wire::Span| {
            let at = span.start;
            *span = map.span(*span).map_err(|_| {
                format!(
                    "placed {what} at {}:{}, outside the region {label}",
                    at.line, at.col
                )
            })?;
            Ok::<_, String>(())
        };
        let path = slashed(&self.source.file.path);
        for symbol in &mut fragment.symbols {
            symbol.file.clone_from(&path);
            if let Some(start) = symbol.body {
                let mut body = wire::Span {
                    start,
                    end: symbol.body_end.unwrap_or(symbol.span.end),
                };
                put("a body", &mut body)?;
                symbol.body = Some(body.start);
                symbol.body_end = symbol.body_end.map(|_| body.end);
            }
            put("a symbol", &mut symbol.span)?;
            if let Some(extent) = &mut symbol.extent {
                put("a symbol", extent)?;
            }
        }
        for holder in &mut fragment.references {
            for reference in &mut holder.references {
                put("a reference", &mut reference.span)?;
                for argument in &mut reference.arguments {
                    if let Some(function) = &mut argument.function {
                        put("an argument", function)?;
                    }
                }
            }
        }
        for function in &mut fragment.functions {
            for event in &mut function.events {
                put("an event", &mut event.span)?;
            }
        }
        for comment in &mut comments {
            put("a comment", &mut comment.span)?;
        }
        fragment.file.path = path;
        Ok((fragment, comments))
    }

    /// How a message names a region: the host file and the line it starts in.
    pub(crate) fn label(&self, region: &Region) -> String {
        let line = self.lines.position(region.source_range[0] as usize).line;
        format!("{}:{line}", slashed(&self.source.file.path))
    }
}

/// The host files of a unit.
pub(crate) fn hosts<'a>(unit: &Unit<'a>) -> Vec<Host<'a>> {
    unit.files
        .iter()
        .filter(|source| !source.regions.is_empty())
        .map(|source| {
            let path = &source.file.path;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let dir = path.with_file_name(DIR);
            let mut regions: Vec<&Region> = source.regions.iter().collect();
            regions.sort_by_key(|region| region.source_range);
            Host {
                source,
                lines: LineIndex::new(source.text),
                regions: regions
                    .into_iter()
                    .enumerate()
                    .map(|(at, region)| {
                        let path = slashed(&dir.join(format!("{name}.{}", at + 1)));
                        (path, region)
                    })
                    .collect(),
            }
        })
        .collect()
}
