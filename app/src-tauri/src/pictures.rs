//! A single, local, explicitly opened picture. Neither normal translation jobs nor publication
//! can access these bytes. Changing the selected pack invalidates the picture and its preview.
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use moru_core::{
    archive::{NewMember, write_zip_to},
    glossary::store::is_locale,
    output,
    raster::{self, Candidate, Rect},
    scanner::minecraft_version,
};
use moru_llm::{Model, cost::calculate_usage_cost};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{is_local_provider, rated, reads_only_text};
use crate::picture_models::vision_usage;
use crate::prompts::{Lang, count, price, unpriced, usd};
use crate::{
    FolderPurpose, Workbench, blocking, canonical_dir, detail, jobs::check_source, lock, path_text,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PictureRegion {
    pub rect: Rect,
    pub source: String,
    pub translation: String,
}

impl PictureRegion {
    pub(crate) fn validate_text(&self) -> Result<(), String> {
        if self.source.trim().is_empty() {
            return Err("The vision result is missing its source text.".into());
        }
        self.validate_edit()
    }

    fn validate_edit(&self) -> Result<(), String> {
        if self.translation.trim().is_empty() {
            return Err("Enter the translated text.".into());
        }
        for text in [&self.source, &self.translation] {
            if text.len() > 512 || text.chars().any(|c| c.is_control() && c != '\n') {
                return Err("Each text field may use up to 512 UTF-8 bytes and no control characters except line breaks.".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureMode {
    Box,
    Redraw,
}

#[derive(Serialize)]
pub struct PictureOriginal {
    id: Uuid,
    width: u32,
    height: u32,
    png: String,
}
#[derive(Serialize)]
pub struct PicturePreview {
    token: Uuid,
    png: String,
}
struct Original {
    id: Uuid,
    root: PathBuf,
    candidate: Candidate,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    display: Vec<u8>,
}

/// Reading the text of one picture with a paid model.
fn analysis_consent(
    locale: &str,
    model: &Model,
    picture: &Original,
    source: &str,
    target: &str,
) -> (&'static str, String) {
    let lang = Lang::of(locale);
    let title = lang.pick([
        "이미지 글자 읽기",
        "Read image text",
        "画像の文字を読み取る",
        "识别图片文字",
    ]);
    let name = &model.name;
    let question = match lang {
        Lang::Ko => format!("{name} 모델로 이미지 1장의 글자를 읽을까요?"),
        Lang::En => format!("Read the text in 1 image with {name}?"),
        Lang::Ja => format!("{name} で画像 1 枚の文字を読み取りますか？"),
        Lang::Zh => format!("使用 {name} 识别 1 张图片中的文字吗？"),
    };
    // The reply is priced at its token cap, so this is an upper estimate.
    let cost = if rated(model) {
        let mut usage = vision_usage(picture.width, picture.height, source, target);
        format!(
            "≈ {}",
            usd(calculate_usage_cost(&model.cost, &mut usage, None).total)
        )
    } else {
        price(lang, model)
    };
    let (width, height) = (picture.width, picture.height);
    let place = format!("{} · {width} × {height} px", picture.candidate.path);
    let model = format!("{}/{} · {cost}", model.provider, model.id);
    (
        title,
        format!("{question}\n{place} · {source} → {target}\n{model}"),
    )
}

/// Redrawing the chosen regions of one picture with the paid image editor.
fn redraw_consent(
    locale: &str,
    model: &str,
    picture: &Original,
    regions: usize,
    target: &str,
) -> (&'static str, String) {
    let lang = Lang::of(locale);
    let title = lang.pick([
        "이미지 글자 다시 그리기",
        "Redraw image text",
        "画像の文字を描き直す",
        "重绘图片文字",
    ]);
    let regions = count(regions);
    let question = match lang {
        Lang::Ko => format!("글자 {regions}곳을 다시 그릴까요?"),
        Lang::En => format!("Redraw {regions} text regions?"),
        Lang::Ja => format!("文字 {regions} か所を描き直しますか？"),
        Lang::Zh => format!("重绘 {regions} 处文字吗？"),
    };
    let image = lang.pick(["이미지 1장", "1 image", "画像 1 枚", "1 张图片"]);
    let (width, height) = (picture.width, picture.height);
    let place = format!("{} · {width} × {height} px", picture.candidate.path);
    // The catalog lists no price for image edits.
    let model = format!("{model} · {image} · {}", unpriced(lang));
    (title, format!("{question}\n{place} · {target}\n{model}"))
}
struct Preview {
    token: Uuid,
    png: Arc<Vec<u8>>,
    target: String,
}
#[derive(Default)]
pub(super) struct PictureDesk {
    listed: Option<(PathBuf, Arc<Vec<Candidate>>)>,
    open: Option<Arc<Original>>,
    preview: Option<Preview>,
}

impl Workbench {
    pub async fn picture_list(&self) -> Result<Arc<Vec<Candidate>>, String> {
        let _lease = self.lease("#picture", None)?;
        let root = self.selection()?.path;
        let folder = root.clone();
        let list = Arc::new(
            blocking(move || {
                check_source(&folder)?;
                raster::discover(&folder)
            })
            .await?,
        );
        if self.selection()?.path != root {
            return Err("The selected pack changed. Open the image list again.".into());
        }
        *lock(&self.0.pictures) = PictureDesk {
            listed: Some((root, list.clone())),
            ..Default::default()
        };
        Ok(list)
    }

    pub async fn picture_open(&self, path: String) -> Result<PictureOriginal, String> {
        let _lease = self.lease("#picture", None)?;
        let root = self.selection()?.path;
        let candidate = {
            let state = lock(&self.0.pictures);
            state
                .listed
                .as_ref()
                .filter(|(p, _)| p == &root)
                .and_then(|(_, entries)| entries.iter().find(|c| c.path == path))
                .cloned()
                .ok_or("Choose a picture from the current pack list.")?
        };
        let original = blocking(move || {
            let bytes = raster::load(&root, &candidate)?;
            let (width, height) = raster::dimensions(&bytes)?;
            let display = raster::model_png(&bytes)?;
            Ok(Original {
                id: Uuid::new_v4(),
                root,
                candidate,
                width,
                height,
                bytes,
                display,
            })
        })
        .await?;
        if original.root != self.selection()?.path {
            return Err("The selected pack changed.".into());
        }
        let reply = PictureOriginal {
            id: original.id,
            width: original.width,
            height: original.height,
            png: STANDARD.encode(&original.display),
        };
        let mut state = lock(&self.0.pictures);
        state.open = Some(Arc::new(original));
        state.preview = None;
        Ok(reply)
    }

    fn current_picture(&self, id: Uuid) -> Result<Arc<Original>, String> {
        let root = self.selection()?.path;
        lock(&self.0.pictures)
            .open
            .as_ref()
            .filter(|picture| picture.id == id && picture.root == root)
            .cloned()
            .ok_or_else(|| "This picture is no longer open.".into())
    }

    pub async fn picture_analyze(
        &self,
        id: Uuid,
        model: String,
        source: String,
        target: String,
    ) -> Result<Vec<PictureRegion>, String> {
        let _lease = self.lease("#picture", None)?;
        let original = self.current_picture(id)?;
        if !is_locale(&source) || !is_locale(&target) || source == target {
            return Err("Choose two different Minecraft languages.".into());
        }
        if model.len() > 240 {
            return Err("Invalid vision model.".into());
        }
        let facts = self.resolve_model(&model)?;
        if reads_only_text(&facts) {
            return Err("Select an image-capable API or local model. Image analysis is not part of this app's plan connections.".into());
        }
        // Only spending asks: a local model reads the picture at once.
        if !is_local_provider(&facts.provider) {
            let locale = self.settings().ui_locale;
            let (title, message) = analysis_consent(&locale, &facts, &original, &source, &target);
            self.approve(title, message).await?;
        }
        self.current_picture(id)?;
        let result = self
            .inspect_picture(
                &model,
                &original.display,
                original.width,
                original.height,
                &source,
                &target,
            )
            .await?;
        self.current_picture(id)?;
        Ok(result)
    }

    pub async fn picture_preview(
        &self,
        id: Uuid,
        regions: Vec<PictureRegion>,
        mode: PictureMode,
        model: String,
        target: String,
        overlay: Option<String>,
    ) -> Result<PicturePreview, String> {
        let _lease = self.lease("#picture", None)?;
        let original = self.current_picture(id)?;
        lock(&self.0.pictures).preview = None;
        if !is_locale(&target) {
            return Err("Invalid target language.".into());
        }
        let rects = validate_regions(&original, &regions)?;
        let png = match mode {
            PictureMode::Box => {
                let overlay = overlay
                    .filter(|input| input.len() <= 24 * 1024 * 1024)
                    .ok_or("The local overlay is missing or too large.")?;
                blocking(move || {
                    let png = STANDARD
                        .decode(overlay)
                        .map_err(|_| "Invalid overlay encoding.")?;
                    raster::composite(&original.bytes, &png, &rects)
                })
                .await?
            }
            PictureMode::Redraw => {
                if overlay.is_some() || model.len() > 240 || model.chars().any(char::is_control) {
                    return Err("Invalid image edit request.".into());
                }
                let pic = original.clone();
                let masks = rects.clone();
                let (canvas, mask) =
                    blocking(move || raster::edit_canvas(&pic.bytes, &masks)).await?;
                if !model
                    .split_once('/')
                    .is_some_and(|(provider, _)| is_local_provider(provider))
                {
                    let locale = self.settings().ui_locale;
                    let (title, message) =
                        redraw_consent(&locale, &model, &original, regions.len(), &target);
                    self.approve(title, message).await?;
                }
                self.current_picture(id)?;
                let edited = self
                    .redraw_picture(&model, canvas, mask, &regions, &target)
                    .await?;
                blocking(move || raster::composite_canvas(&original.bytes, &edited, &rects)).await?
            }
        };
        self.current_picture(id)?;
        let token = Uuid::new_v4();
        let b64 = STANDARD.encode(&png);
        lock(&self.0.pictures).preview = Some(Preview {
            token,
            png: Arc::new(png),
            target,
        });
        Ok(PicturePreview { token, png: b64 })
    }

    pub async fn picture_save(&self, id: Uuid, token: Uuid) -> Result<Option<String>, String> {
        let _lease = self.lease("#picture", None)?;
        let original = self.current_picture(id)?;
        let (png, target) = {
            let state = lock(&self.0.pictures);
            let preview = state
                .preview
                .as_ref()
                .filter(|p| p.token == token)
                .ok_or("Preview the image again before saving.")?;
            (preview.png.clone(), preview.target.clone())
        };
        let Some(directory) = self.pick(FolderPurpose::Export).await? else {
            return Ok(None);
        };
        self.current_picture(id)?;
        blocking(move || {
            let directory = canonical_dir(&directory)?;
            if directory.starts_with(&original.root) {
                return Err("Choose an output folder outside the original modpack.".into());
            }
            check_source(&original.root)?;
            if raster::load(&original.root, &original.candidate)? != original.bytes {
                return Err(
                    "The original image changed. Reopen the picture before exporting.".into(),
                );
            }
            let version = minecraft_version::detect(&original.root);
            let format = output::pack_format_for_minecraft_version(
                version.as_deref(),
                output::DEFAULT_PACK_FORMAT,
            );
            let meta = output::pack_metadata(
                format,
                &format!("moru · {target} · {}", original.candidate.asset),
            );
            let mut file = tempfile::NamedTempFile::new_in(&directory).map_err(detail)?;
            write_zip_to(
                file.as_file_mut(),
                &[
                    NewMember {
                        name: "pack.mcmeta",
                        data: meta.as_bytes(),
                        deflate: true,
                    },
                    NewMember {
                        name: &original.candidate.asset,
                        data: &png,
                        deflate: false,
                    },
                ],
            )
            .map_err(detail)?;
            file.flush().map_err(detail)?;
            file.as_file().sync_all().map_err(detail)?;
            let path = directory.join(format!("moru-image-{target}-{token}.zip"));
            file.persist_noclobber(&path).map_err(detail)?;
            Ok(Some(path_text(&path)))
        })
        .await
    }
}

fn validate_regions(pic: &Original, regions: &[PictureRegion]) -> Result<Vec<Rect>, String> {
    if regions.len() > crate::picture_models::MAX_PICTURE_REGIONS {
        return Err("Select at most 32 regions in one image.".into());
    }
    for region in regions {
        region.validate_edit()?;
    }
    let rects = regions.iter().map(|r| r.rect).collect::<Vec<_>>();
    raster::validate(pic.width, pic.height, &rects)?;
    Ok(rects)
}

#[cfg(test)]
mod tests {
    use moru_llm::Protocol;

    use super::*;

    fn picture() -> Original {
        Original {
            id: Uuid::nil(),
            root: PathBuf::new(),
            candidate: Candidate {
                path: "assets/demo/textures/gui/title.png".into(),
                asset: "assets/demo/textures/gui/title.png".into(),
            },
            width: 1024,
            height: 512,
            bytes: Vec::new(),
            display: Vec::new(),
        }
    }

    #[test]
    fn paid_picture_prompts_are_one_question_and_numbers() {
        let mut model = Model::unlisted("anthropic", "fixture", Protocol::AnthropicMessages, "");
        let (title, message) = analysis_consent("ko", &model, &picture(), "en_us", "ko_kr");
        assert_eq!(title, "이미지 글자 읽기");
        assert_eq!(
            message,
            "fixture 모델로 이미지 1장의 글자를 읽을까요?\n\
             assets/demo/textures/gui/title.png · 1024 × 512 px · en_us → ko_kr\n\
             anthropic/fixture · 단가 정보 없음"
        );
        model.cost.rates.input = 3.0;
        model.cost.rates.output = 15.0;
        let mut usage = vision_usage(1024, 512, "en_us", "ko_kr");
        // The prompt, at least a token per 400 pixels and the whole reply.
        assert!(usage.input > 1024 * 512 / 400 && usage.output == 4096);
        let cost = usd(calculate_usage_cost(&model.cost, &mut usage, None).total);
        let (_, message) = analysis_consent("en", &model, &picture(), "en_us", "ko_kr");
        assert!(
            message.ends_with(&format!("\nanthropic/fixture · ≈ {cost}")),
            "{message}"
        );
        let (title, message) = redraw_consent("en", "openai/gpt-image-1.5", &picture(), 3, "ko_kr");
        assert_eq!(title, "Redraw image text");
        assert_eq!(
            message,
            "Redraw 3 text regions?\n\
             assets/demo/textures/gui/title.png · 1024 × 512 px · ko_kr\n\
             openai/gpt-image-1.5 · 1 image · Price unknown"
        );
    }
}
