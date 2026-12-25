use gpui_kit::{AssetSource, Result, SharedString, assets::Assets as KitAssets};
use std::borrow::Cow;

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        [$((
            concat!("selisik/", $name),
            include_bytes!(concat!("../assets/icons/", $name)).as_slice(),
        )),*]
    };
}

const FILES: [(&str, &[u8]); 15] = files![
    "backup.svg",
    "database.svg",
    "dock_to_left.svg",
    "dock_to_left_filled.svg",
    "dock_to_right.svg",
    "dock_to_right_filled.svg",
    "github.svg",
    "logo.svg",
    "mariadb.svg",
    "mysql.svg",
    "pin.svg",
    "pin_outline.svg",
    "postgresql.svg",
    "redis.svg",
    "sqlite.svg",
];

/// The fonts the icons come from.
pub fn icon_fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        include_bytes!("../assets/fonts/MaterialIcons.ttf").into(),
        include_bytes!("../assets/fonts/MaterialIconsOutlined.ttf").into(),
    ]
}

/// Selisik's images, and those of the toolkit's controls.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match FILES.iter().find(|(name, _)| *name == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => KitAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut found = KitAssets.list(path)?;
        let own = FILES.iter().filter(|(name, _)| name.starts_with(path));
        found.extend(own.map(|(name, _)| SharedString::from(*name)));
        Ok(found)
    }
}
