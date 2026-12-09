//! Scan-event column mapping and the daily visitor salt.

use crate::{db_err, parse_ts, SqliteBackend};
use chrono::{Duration, NaiveDate};
use qr_core::*;
use sqlx::sqlite::SqliteRow;
use sqlx::Row;

pub(crate) fn device_str(d: DeviceClass) -> &'static str {
    match d {
        DeviceClass::Mobile => "mobile",
        DeviceClass::Tablet => "tablet",
        DeviceClass::Desktop => "desktop",
        DeviceClass::Bot => "bot",
        DeviceClass::Other => "other",
    }
}

pub(crate) fn os_str(o: Os) -> &'static str {
    match o {
        Os::Ios => "ios",
        Os::Android => "android",
        Os::Windows => "windows",
        Os::MacOs => "macos",
        Os::Linux => "linux",
        Os::ChromeOs => "chromeos",
        Os::Other => "other",
    }
}

fn device_from(s: &str) -> Result<DeviceClass> {
    Ok(match s {
        "mobile" => DeviceClass::Mobile,
        "tablet" => DeviceClass::Tablet,
        "desktop" => DeviceClass::Desktop,
        "bot" => DeviceClass::Bot,
        "other" => DeviceClass::Other,
        o => return Err(Error::Storage(format!("bad device {o:?}"))),
    })
}

fn os_from(s: &str) -> Result<Os> {
    Ok(match s {
        "ios" => Os::Ios,
        "android" => Os::Android,
        "windows" => Os::Windows,
        "macos" => Os::MacOs,
        "linux" => Os::Linux,
        "chromeos" => Os::ChromeOs,
        "other" => Os::Other,
        o => return Err(Error::Storage(format!("bad os {o:?}"))),
    })
}

pub(crate) fn event_from_row(r: &SqliteRow) -> Result<ScanEvent> {
    let opt = |c: &str| r.try_get::<Option<String>, _>(c).map_err(db_err);
    Ok(ScanEvent {
        id: ScanEventId(r.try_get("id").map_err(db_err)?),
        qrcode_id: QrcodeId(r.try_get("qrcode_id").map_err(db_err)?),
        scanned_at: parse_ts(&r.try_get::<String, _>("scanned_at").map_err(db_err)?)?,
        meta: ScanMeta {
            device: opt("device")?.as_deref().map(device_from).transpose()?,
            os: opt("os")?.as_deref().map(os_from).transpose()?,
            country: opt("country")?.as_deref().and_then(Country::parse),
            visitor: opt("visitor")?,
        },
    })
}

impl SqliteBackend {
    pub(crate) async fn daily_salt_impl(
        &self,
        day: NaiveDate,
        candidate: [u8; 32],
    ) -> Result<[u8; 32]> {
        let key = day.format("%Y-%m-%d").to_string();
        let cutoff = (day - Duration::days(1)).format("%Y-%m-%d").to_string();
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        sqlx::query("DELETE FROM scan_salts WHERE day < ?")
            .bind(&cutoff)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        sqlx::query("INSERT OR IGNORE INTO scan_salts (day, salt) VALUES (?, ?)")
            .bind(&key)
            .bind(&candidate[..])
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        let (salt,): (Vec<u8>,) = sqlx::query_as("SELECT salt FROM scan_salts WHERE day = ?")
            .bind(&key)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        salt.try_into()
            .map_err(|_| Error::Storage("bad stored salt length".into()))
    }
}
