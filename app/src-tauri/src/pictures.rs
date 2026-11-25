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
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

fn consent(locale: &str, edit: bool) -> (&'static str, &'static str) {
    match (locale, edit) {
        ("en", false) => (
            "Read text from this image?",
            "One request sends this image and language pair to the selected model. Charges may apply.",
        ),
        ("en", true) => (
            "Redraw these text regions?",
            "One image edit sends the image, mask and approved translations. This can cost extra, separately from analysis.",
        ),
        ("ja", false) => (
            "画像の文字を読み取りますか？",
            "この画像と翻訳言語を選んだモデルに1回送信します。料金が発生する場合があります。",
        ),
        ("ja", true) => (
            "選んだ文字を描き直しますか？",
            "画像、マスク、確認済みの訳文を1回送信します。解析とは別に編集料金が発生する場合があります。",
        ),
        ("zh-CN", false) => (
            "识别图片中的文字？",
            "将这张图片和语言对发送给所选模型一次，可能产生费用。",
        ),
        ("zh-CN", true) => (
            "重绘选定文字区域？",
            "将图片、遮罩和已确认的译文发送一次。编辑费用与识别费用分开计算。",
        ),
        (_, false) => (
            "이미지 글자를 읽을까요?",
            "선택한 이미지와 언어 쌍을 모델에 1회 보내요. 사용료가 발생할 수 있어요.",
        ),
        (_, true) => (
            "선택한 글자를 다시 그릴까요?",
            "이미지와 마스크, 확인한 번역을 1회 보내요. 분석과 별도로 이미지 편집 비용이 들 수 있어요.",
        ),
    }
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
        if crate::models::is_chatgpt(&self.resolve_model(&model)?) {
            return Err("Select an image-capable API or local model. Image analysis is not part of this app's ChatGPT connection.".into());
        }
        let (title, notice) = consent(&self.settings().ui_locale, false);
        self.approve(
            title,
            format!(
                "{} ({} × {} px)\n{} → {}\n{model}\n\n{notice}",
                original.candidate.path, original.width, original.height, source, target
            ),
        )
        .await?;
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
                let (title, notice) = consent(&self.settings().ui_locale, true);
                self.approve(
                    title,
                    format!(
                        "{} ({} × {} px)\n{model} · {target}\n\n{notice}",
                        original.candidate.path, original.width, original.height
                    ),
                )
                .await?;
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
