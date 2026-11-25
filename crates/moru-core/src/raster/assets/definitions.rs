use std::collections::HashSet;

use serde::Deserialize;

use super::{eligible_texture, resource_path, resource_segment, texture_tail};

#[derive(Default)]
pub(super) struct Exclusions {
    exact: HashSet<String>,
    atlas_dirs: HashSet<String>,
    unicode_pages: Vec<(String, String)>,
}

impl Exclusions {
    pub(super) fn len(&self) -> usize {
        self.exact.len() + self.atlas_dirs.len() + self.unicode_pages.len()
    }

    pub(super) fn contains(&self, asset: &str) -> bool {
        self.exact.contains(asset)
            || texture_tail(asset).is_some_and(|tail| {
                tail.match_indices('/')
                    .any(|(i, _)| self.atlas_dirs.contains(&tail[..i]))
            })
            || self.unicode_pages.iter().any(|(before, after)| {
                asset
                    .strip_prefix(before.as_str())
                    .and_then(|rest| rest.strip_suffix(after.as_str()))
                    .is_some_and(|page| {
                        page.len() == 2 && page.bytes().all(|b| b.is_ascii_hexdigit())
                    })
            })
    }

    pub(super) fn sidecar(&mut self, asset: &str) {
        if eligible_texture(asset) {
            self.exact.insert(asset.to_owned());
        }
    }

    // Bitmap resources are relative to `textures/` and unqualified resource
    // locations use Minecraft's namespace. Resolve across all scanned packs.
    // https://minecraft.wiki/w/Font_definition#Bitmap_provider
    pub(super) fn font(&mut self, bytes: &[u8]) {
        let Ok(font) = serde_json::from_slice::<Font>(strip_bom(bytes)) else {
            return;
        };
        for provider in font.providers {
            match unqualified_type(&provider.kind) {
                "bitmap" => {
                    if let Some(file) = provider.file {
                        self.texture(&file, false);
                    }
                }
                "legacy_unicode" => {
                    if let Some(template) = provider.template {
                        let Some((namespace, path)) = resource_location(&template) else {
                            continue;
                        };
                        let path = path.strip_prefix("textures/").unwrap_or(path);
                        let Some((before, after)) = path.split_once("%s") else {
                            continue;
                        };
                        if resource_path(&format!("{before}00{after}")) {
                            self.unicode_pages.push((
                                format!("assets/{namespace}/textures/{before}"),
                                after.to_owned(),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Files used in a defined sprite atlas are ineligible even if their names
    // look like standalone GUI/guide images. Filters only remove sprites.
    // https://minecraft.wiki/w/Atlas#Sprite_source_types
    pub(super) fn atlas(&mut self, bytes: &[u8]) {
        let Ok(atlas) = serde_json::from_slice::<Atlas>(strip_bom(bytes)) else {
            return;
        };
        for source in atlas.sources {
            match unqualified_type(&source.kind) {
                "directory" => {
                    if let Some(path) = source.source.filter(|value| resource_path(value)) {
                        self.atlas_dirs.insert(path);
                    }
                }
                "single" | "unstitch" => {
                    if let Some(asset) = source.resource {
                        self.texture(&asset, true);
                    }
                }
                "paletted_permutations" => {
                    for asset in source
                        .textures
                        .iter()
                        .chain(source.palette_key.iter())
                        .chain(source.permutations.values())
                    {
                        self.texture(asset, true);
                    }
                }
                _ => {}
            }
        }
    }

    fn texture(&mut self, id: &str, implicit_extension: bool) {
        let Some((namespace, path)) = resource_location(id) else {
            return;
        };
        if !resource_path(path) || (!implicit_extension && !path.ends_with(".png")) {
            return;
        }
        let suffix = if path.ends_with(".png") { "" } else { ".png" };
        // Some loose font packs explicitly include the textures/ prefix.
        for path in std::iter::once(path).chain(path.strip_prefix("textures/")) {
            let asset = format!("assets/{namespace}/textures/{path}{suffix}");
            if eligible_texture(&asset) {
                self.exact.insert(asset);
            }
        }
    }
}

fn unqualified_type(kind: &str) -> &str {
    kind.strip_prefix("minecraft:").unwrap_or(kind)
}

fn resource_location(value: &str) -> Option<(&str, &str)> {
    let (namespace, path) = value.split_once(':').unwrap_or(("minecraft", value));
    resource_segment(namespace).then_some((namespace, path))
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

#[derive(Deserialize)]
struct Font {
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
struct Provider {
    #[serde(rename = "type")]
    kind: String,
    file: Option<String>,
    template: Option<String>,
}

#[derive(Deserialize)]
struct Atlas {
    sources: Vec<AtlasSource>,
}

#[derive(Deserialize)]
struct AtlasSource {
    #[serde(rename = "type")]
    kind: String,
    source: Option<String>,
    resource: Option<String>,
    #[serde(default)]
    textures: Vec<String>,
    palette_key: Option<String>,
    #[serde(default)]
    permutations: std::collections::HashMap<String, String>,
}
