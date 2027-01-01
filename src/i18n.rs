//! Resolve once at process startup. Workers and GPUI use the same language.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Tr,
}

static TURKISH: AtomicBool = AtomicBool::new(false);

impl Language {
    pub fn select(self) {
        TURKISH.store(
            match self {
                Self::Auto => system_is_turkish(),
                Self::En => false,
                Self::Tr => true,
            },
            Ordering::Relaxed,
        );
    }
}

fn is_tr(tag: &str) -> bool {
    tag.split(['-', '_', '.', '@'])
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case("tr"))
}

fn system_is_turkish() -> bool {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key)
            && !value.is_empty()
        {
            return is_tr(&value);
        }
    }
    #[cfg(windows)]
    {
        // SAFETY: no arguments. Compare the primary language ID (LANG_TURKISH).
        unsafe {
            windows_sys::Win32::Globalization::GetUserDefaultUILanguage()
                & 0x3ff
                == 0x1f
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
            .is_ok_and(|out| is_tr(String::from_utf8_lossy(&out.stdout).trim()))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    false
}

pub fn turkish() -> bool {
    TURKISH.load(Ordering::Relaxed)
}

pub fn t(english: &str) -> &str {
    if turkish() {
        translate(english)
    } else {
        english
    }
}

// Keep both format strings checked by the compiler. Arguments, including
// file names and OS errors, never pass through the translation table.
#[macro_export]
macro_rules! tf {
    ($en:literal, $tr:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::turkish() {
            format!($tr $(, $arg)*)
        } else {
            format!($en $(, $arg)*)
        }
    };
}

pub fn decimal(value: String) -> String {
    if turkish() {
        value.replace('.', ",")
    } else {
        value
    }
}

pub fn duration(ms: u64) -> String {
    let seconds = decimal(format!("{:.2}", ms as f64 / 1000.0));
    tf!("{seconds} s", "{seconds} sn")
}

fn translate(english: &str) -> &str {
    match english {
        "Copy with mcopy" => "mcopy ile kopyala",
        "Paste with mcopy" => "mcopy ile yapıştır",
        "Paste here with mcopy" => "mcopy ile buraya yapıştır",
        "Queued" => "Kuyrukta",
        "Move up" => "Yukarı taşı",
        "Move down" => "Aşağı taşı",
        "Remove" => "Kaldır",
        "Unlimited" => "Sınırsız",
        "Speed limit" => "Hız sınırı",
        "On" => "Açık",
        "Off" => "Kapalı",
        "Default" => "Varsayılan",
        "Asynchronous file and folder copy tool" => {
            "Dosya ve klasör kopyalama aracı"
        },
        "Source folder (legacy mode)" => "Kaynak klasör (doğrudan kopyalama)",
        "Target folder (legacy mode)" => "Hedef klasör (doğrudan kopyalama)",
        "Number of concurrent copy tasks" => "Aynı anda çalışacak işçi sayısı",
        "Existing files (paste prompts by default, terminal copies overwrite)" => {
            "Mevcut dosyalarda yapılacak işlem (yapıştırırken sor, terminalde üzerine yaz)"
        },
        "Copy in bounded batches with an unknown total (direct copies only)" => {
            "Toplamı beklemeden küçük gruplar hâlinde kopyala (yalnızca doğrudan kopyalama)"
        },
        "Checkpoint a verified direct copy for recovery after an interruption" => {
            "Doğrulamalı doğrudan kopyalamayı kesintiden sonra sürdürmek için kaydet"
        },
        "Disable the terminal progress bars" => {
            "Terminalde ilerleme çubuklarını gizle"
        },
        "Interface language (auto follows the system)" => {
            "Arayüz dili (auto sistem dilini kullanır)"
        },
        "Combined transfer limit in MiB/s (0 = unlimited)" => {
            "Toplam hız sınırı, MiB/sn (0 = sınırsız)"
        },
        "Verify staged output with SHA-256" => {
            "Geçici kopyayı SHA-256 ile doğrula"
        },
        "Skip the optional output reread (recovery always verifies)" => {
            "Çıktıyı yeniden okumayı atla (kurtarmada doğrulama zorunlu)"
        },
        "Record a local history entry without paths" => {
            "Geçmişe dosya yolları olmadan yerel kayıt ekle"
        },
        "Do not record a history entry" => "Geçmişe kayıt ekleme",
        "Show, save or reset preferences (settings set uses the options below)" => {
            "Tercihleri göster, kaydet veya sıfırla (settings set aşağıdaki seçenekleri kullanır)"
        },
        "View, enable, disable or clear path-free copy history" => {
            "Dosya yolu içermeyen geçmişi göster, aç, kapat veya temizle"
        },
        "Register the file manager integration for the current user" => {
            "Geçerli kullanıcı için dosya yöneticisi menülerini kur"
        },
        "Remove the file manager integration" => {
            "Dosya yöneticisi menülerini kaldır"
        },
        "Also remove the machine-wide entries left by mcopy 0.2" => {
            "mcopy 0.2 sürümünden kalan sistem genelindeki kayıtları da kaldır"
        },
        "Copy paths into the clipboard" => "Yolları panoya kopyala",
        "Files or folders to copy" => "Kopyalanacak dosya veya klasörler",
        "Append to the existing clipboard payload" => {
            "Mevcut pano seçimine ekle"
        },
        "Read clipboard paths and copy them into the target folder" => {
            "Panodaki öğeleri hedef klasöre kopyala"
        },
        "Target folder" => "Hedef klasör",
        "Continue, restart or discard a checkpointed direct copy" => {
            "Yarım kalan kopyalamayı sürdür, baştan başlat veya temizle"
        },
        "Clear the clipboard payload" => "Pano seçimini temizle",
        "Print what is currently copied" => "Panodaki seçimi göster",
        "Language" => "Dil",
        "System" => "Sistem",
        "History" => "Geçmiş",
        "Output verification" => "Çıktı doğrulaması",
        "No file paths · 30 days · up to 100 entries" => {
            "Dosya yolları kaydedilmez · 30 gün · en fazla 100 kayıt"
        },
        "History cleared." => "Geçmiş temizlendi.",
        "Recovery" => "Kurtarma",
        "Paste" => "Yapıştır",
        "Incomplete" => "Tamamlanmadı",
        "Error" => "Hata",
        "Copy" => "Kopyala",
        "Copy + verify" => "Kopyala ve doğrula",
        "Retry failed" => "Hatalıları yinele",
        "Close" => "Kapat",
        "Cancel" => "İptal",
        "Open Log" => "Günlüğü aç",
        "Both check the source. Copy + verify also checks the output." => {
            "İki seçenek de kaynağı denetler. Kopyala ve doğrula, çıktıyı da denetler."
        },
        "Ready to copy" => "Kopyalamaya hazır",
        "Copy Failed" => "Kopyalama başarısız",
        "Failed" => "Başarısız",
        "Could not complete the copy operation." => "Kopyalama tamamlanamadı.",
        "Cancelled" => "İptal edildi",
        "Stopped" => "Durduruldu",
        "Copy stopped before the next item." => {
            "Sonraki öğeye geçilmeden kopyalama durdu."
        },
        "Completed" => "Tamamlandı",
        "Done" => "Bitti",
        "All items were copied." => "Tüm öğeler kopyalandı.",
        "Cancelling" => "İptal ediliyor",
        "Pause" => "Duraklat",
        "Finishing active copies before exit." => {
            "Çıkmadan önce etkin kopyalar tamamlanıyor."
        },
        "Paused" => "Duraklatıldı",
        "Resume" => "Sürdür",
        "Waiting to resume the queue." => "Kuyruğun sürdürülmesi bekleniyor.",
        "Copying Items" => "Öğeler kopyalanıyor",
        "Preparing the copy queue." => "Kopyalama kuyruğu hazırlanıyor.",
        "mcopy - Copy incomplete" => "mcopy - Kopyalama eksik",
        "mcopy - Completed" => "mcopy - Tamamlandı",
        "mcopy - Cancelled" => "mcopy - İptal edildi",
        "mcopy - Failed" => "mcopy - Başarısız",
        "mcopy - Cancelling" => "mcopy - İptal ediliyor",
        "mcopy - Paused" => "mcopy - Duraklatıldı",
        "mcopy - Preparing" => "mcopy - Hazırlanıyor",
        "mcopy - Copying" => "mcopy - Kopyalanıyor",
        "File and folder conflict" => "Dosya ve klasör çakışması",
        "File already exists" => "Dosya zaten var",
        "Apply to all remaining conflicts" => "Kalan tüm çakışmalara uygula",
        "Skip" => "Atla",
        "Keep Both" => "İkisini de tut",
        "Replace" => "Değiştir",
        "mcopy - File Conflict" => "mcopy - Dosya çakışması",
        "unknown time" => "zaman bilinmiyor",
        "Checking files and applying your choice…" => {
            "Dosyalar kontrol ediliyor ve seçiminiz uygulanıyor…"
        },
        "Partial copy discarded." => "Yarım kopya temizlendi.",
        "Copy completed." => "Kopyalama tamamlandı.",
        "Interrupted copy" => "Yarım kalan kopyalama",
        "Discard" => "Temizle",
        "Restart" => "Baştan başlat",
        "OK" => "Tamam",
        "Download and install it now? mcopy verifies the download before running it." => {
            "Şimdi indirilip kurulsun mu? mcopy kurulum dosyasını çalıştırmadan önce doğrular."
        },
        "This install has to be updated by hand. Open the releases page to download it." => {
            "Bu kurulum elle güncellenmelidir. İndirmek için sürümler sayfasını açın."
        },
        "Downloading and verifying…" => "İndiriliyor ve doğrulanıyor…",
        "Releases" => "Sürümler",
        "Update" => "Güncelle",
        "Not now" => "Şimdi değil",
        "The installer is starting. mcopy will close so it can finish." => {
            "Kurulum başlıyor. Kurulumun tamamlanması için mcopy kapanacak."
        },
        "The installer is open. Follow it to finish updating mcopy." => {
            "Kurulum açıldı. Güncellemeyi tamamlamak için yönergeleri izleyin."
        },
        "Updated. The new version starts the next time you run mcopy." => {
            "Güncellendi. Bir sonraki açılışta yeni sürüm başlayacak."
        },
        "source changed during copy" => "kopyalama sırasında kaynak değişti",
        "destination changed during copy" => {
            "kopyalama sırasında hedef değişti"
        },
        "destination checksum mismatch" => "hedefin sağlama toplamı eşleşmiyor",
        "permission denied" => "erişim izni yok",
        "source no longer exists" => "kaynak artık mevcut değil",
        "drive or network share unavailable" => {
            "sürücüye veya ağ paylaşımına ulaşılamıyor"
        },
        "destination is read-only" => "hedef salt okunur",
        "not enough free space" => "yeterli boş alan yok",
        "see the mcopy log for details" => {
            "ayrıntılar için mcopy günlüğüne bakın"
        },
        "Wait for the file to stop changing and retry." => {
            "Dosyada yapılan değişiklikler bittikten sonra yeniden deneyin."
        },
        "Review the destination before retrying or choose Keep Both." => {
            "Yeniden denemeden önce hedefi kontrol edin veya İkisini de tut seçeneğini kullanın."
        },
        "Check the destination drive and retry." => {
            "Hedef sürücüyü kontrol edip yeniden deneyin."
        },
        "Reconnect the drive or network share and retry." => {
            "Sürücüyü veya ağ paylaşımını yeniden bağlayıp tekrar deneyin."
        },
        "Grant mcopy Full Disk Access in System Settings > Privacy & Security." => {
            "Sistem Ayarları > Gizlilik ve Güvenlik bölümünde mcopy için Tam Disk Erişimi verin."
        },
        "Check source and destination permissions and Controlled Folder Access." => {
            "Kaynak ve hedef izinleriyle Denetimli klasör erişimi ayarını kontrol edin."
        },
        "Check source and destination permissions." => {
            "Kaynak ve hedef izinlerini kontrol edin."
        },
        "Free up space on the destination volume." => {
            "Hedef sürücüde yer açın."
        },
        "Remount the destination as writable." => {
            "Hedefi yazılabilir olarak yeniden bağlayın."
        },
        "Nothing to paste. Use \"Copy with mcopy\" first." => {
            "Yapıştırılacak öğe yok. Önce “mcopy ile kopyala” seçeneğini kullanın."
        },
        "Cannot open the paste lock. Check the mcopy data folder permissions." => {
            "Yapıştırma kilidi açılamıyor. mcopy veri klasörünün izinlerini kontrol edin."
        },
        "A paste is already in progress. Wait for it to finish." => {
            "Yapıştırma sürüyor. Tamamlanmasını bekleyin."
        },
        "No valid file paths were found to copy" => {
            "Kopyalanacak geçerli dosya yolu bulunamadı"
        },
        "No valid file paths were found to append" => {
            "Eklenecek geçerli dosya yolu bulunamadı"
        },
        "could not read the clipboard selection" => "pano seçimi okunamadı",
        "timed out waiting for another mcopy process to finish updating the clipboard state" => {
            "başka bir mcopy işleminin pano güncellemesi beklenirken süre doldu"
        },
        "Copy cancelled" => "Kopyalama iptal edildi",
        "Copy incomplete" => "Kopyalama tamamlanamadı",
        "The destination overlaps a selected source." => {
            "Hedef, seçilen bir kaynakla çakışıyor."
        },
        "Cannot replace a folder with a file. Choose Skip or Keep Both." => {
            "Klasör bir dosyayla değiştirilemez. Atla veya İkisini de tut seçeneğini kullanın."
        },
        "Cannot replace a file or link with a folder. Choose Skip or Keep Both." => {
            "Dosya veya bağlantı bir klasörle değiştirilemez. Atla veya İkisini de tut seçeneğini kullanın."
        },
        "No free copy name" => "Kullanılabilir kopya adı yok",
        "The destination is now the source" => "Hedef artık kaynakla aynı",
        "The destination overlaps the source" => "Hedef kaynakla çakışıyor",
        "A file was replaced by a folder" => "Dosyanın yerini bir klasör aldı",
        "The source folder changed" => "Kaynak klasör değişti",
        "Free space unavailable. Copying until the drive reports a problem." => {
            "Boş alan ölçülemedi. Sürücü hata bildirene kadar kopyalama sürecek."
        },
        "Space estimate excludes unresolved conflicts. Checking them after each choice." => {
            "Alan tahmini bekleyen çakışmaları içermiyor. Her seçimden sonra alan yeniden kontrol edilecek."
        },
        "Cannot locate private app data" => {
            "Kullanıcıya özel veri klasörü bulunamıyor"
        },
        "Missing parent" => "Üst klasör bulunamadı",
        "Unsafe temporary path" => "Geçici dosya yolu güvenli değil",
        "Temporary file was replaced" => "Geçici dosya değiştirildi",
        "Temporary file identity changed" => "Geçici dosyanın kimliği değişti",
        "Another resumable copy is active" => {
            "Sürdürülebilir başka bir kopyalama etkin"
        },
        "No interrupted copy" => "Yarım kalan kopyalama yok",
        "Invalid recovery cursor" => "Kurtarma konumu geçersiz",
        "An interrupted copy exists. Use mcopy recover resume, restart or discard." => {
            "Yarım kalan kopyalama var. mcopy recover resume, restart veya discard komutunu kullanın."
        },
        "Select a fixed conflict policy for resumable copies" => {
            "Sürdürülebilir kopyalama için sabit bir çakışma kuralı seçin"
        },
        "Destination overlaps source" => "Hedef kaynakla çakışıyor",
        "Recovery data overlaps this copy" => {
            "Kurtarma kaydı bu kopyayla çakışıyor"
        },
        "Source disappeared" => "Kaynak kayboldu",
        "Destination parent missing" => "Hedefin üst klasörü bulunamadı",
        "Destination directory changed" => "Hedef klasör değişti",
        "Invalid recovery offset" => "Kurtarma başlangıç konumu geçersiz",
        "Temporary file truncated" => "Geçici dosya eksik",
        "Temporary file changed" => "Geçici dosya değişti",
        "Source changed" => "Kaynak değişti",
        "Output verification failed" => "Çıktı doğrulanamadı",
        "Unexpected named stream on temporary file" => {
            "Geçici dosyada beklenmeyen adlandırılmış akış var"
        },
        "Expected a regular file" => "Normal bir dosya bekleniyordu",
        "Stage has other hard links" => {
            "Geçici dosyanın başka sabit bağlantıları var"
        },
        "Hash worker stopped" => "Özet hesaplama durdu",
        "Hash worker failed" => "Özet hesaplanamadı",
        "Verification worker failed" => "Doğrulama işlemi başarısız oldu",
        "Registered the mcopy file manager integration." => {
            "mcopy dosya yöneticisi menüleri kuruldu."
        },
        "Removed the mcopy file manager integration." => {
            "mcopy dosya yöneticisi menüleri kaldırıldı."
        },
        "Removed the machine-wide entries left by mcopy 0.2." => {
            "mcopy 0.2 sürümünden kalan sistem kayıtları kaldırıldı."
        },
        "Copy failed" => "Kopyalama başarısız",
        "A resumable job exists. Use mcopy recover resume, restart or discard." => {
            "Yarım kalan bir iş var. mcopy recover resume, restart veya discard komutunu kullanın."
        },
        "Nothing is copied." => "Panoda seçim yok.",
        "mcopy in File Explorer" => "Dosya Gezgini’nde mcopy",
        "Right-click files and choose Copy with mcopy. In the destination folder, choose Paste with mcopy." => {
            "Dosyalara sağ tıklayıp “mcopy ile kopyala” seçeneğini kullanın. Hedef klasörde “mcopy ile yapıştır” seçeneğini kullanın."
        },
        "Use 'mcopy paste' for interactive prompts or choose overwrite, skip or rename." => {
            "Etkileşimli seçim için 'mcopy paste' kullanın veya overwrite, skip ya da rename seçin."
        },
        "Source folder is required" => "Kaynak klasör gerekli",
        "Target folder is required" => "Hedef klasör gerekli",
        "Scanning while copying. Total unknown. Free space checked per batch." => {
            "Kopyalama sırasında taranıyor. Toplam henüz bilinmiyor. Boş alan her grupta kontrol edilir."
        },
        "Skipped items were not verified." => "Atlanan öğeler doğrulanmadı.",
        "unknown error" => "bilinmeyen hata",
        "The executable path is invalid" => {
            "Çalıştırılabilir dosya yolu geçersiz"
        },
        "Context menu integration is not supported on this platform" => {
            "Bu platform sağ tık menüsü desteği sunmuyor"
        },
        "Could not determine the home directory" => {
            "Kullanıcının ana klasörü belirlenemedi"
        },
        "Drag mcopy to your Applications folder, then run it from there." => {
            "mcopy uygulamasını Uygulamalar klasörüne sürükleyip oradan çalıştırın."
        },
        "Install mcopy with the provided package, then run the installed copy." => {
            "mcopy paketini kurduktan sonra kurulu uygulamayı çalıştırın."
        },
        "Run the mcopy installer first, then launch mcopy from the Start menu." => {
            "Önce mcopy kurulumunu çalıştırın, ardından Başlat menüsünden mcopy uygulamasını açın."
        },
        "Install the mcopy package first, then launch it from your applications menu." => {
            "Önce mcopy paketini kurun, ardından uygulamalar menüsünden başlatın."
        },
        "Running from a build directory. Install mcopy before registering the menu entries." => {
            "Derleme klasöründen çalıştırılıyor. Menüleri kaydetmeden önce mcopy uygulamasını kurun."
        },
        "no artifact for this platform" => "bu platform için paket yok",
        "this release publishes no checksums" => {
            "bu sürüm için sağlama toplamı yayımlanmamış"
        },
        "missing download directory" => "indirme klasörü yok",
        "the download did not match its published checksum and was discarded" => {
            "indirilen dosya yayımlanan sağlama toplamıyla eşleşmediği için silindi"
        },
        "Incomplete NTFS stream name" => "NTFS akış adı eksik",
        "Unsupported NTFS stream type" => "NTFS akış türü desteklenmiyor",
        "Invalid NTFS stream name" => "NTFS akış adı geçersiz",
        "Replace the existing destination file" => "Hedef dosyanın üzerine yaz",
        "Leave the existing destination file untouched and skip the item" => {
            "Hedef dosyayı değiştirmeden öğeyi atla"
        },
        "Keep both files by appending ` - Copy` (and a counter if needed)" => {
            "Ada ` - Copy` ve gerekirse sayı ekleyerek iki dosyayı da tut"
        },
        "Prompt the caller interactively when a conflict is encountered" => {
            "Çakışma olduğunda kullanıcıya sor"
        },
        "Update metadata too large" => "Güncelleme bilgileri çok büyük",
        "no cache directory on this system" => {
            "Bu sistemde önbellek klasörü yok"
        },
        "Installer changed after download" => {
            "İndirmeden sonra kurulum dosyası değişti"
        },
        "Missing SystemRoot" => "SystemRoot bulunamadı",
        "Missing install folder" => "Kurulum klasörü bulunamadı",
        "Could not verify a matching Windows publisher. Check the release manually." => {
            "Windows yayımcısı doğrulanamadı. Sürümü elle kontrol edin."
        },
        "could not determine the AppImage's directory" => {
            "AppImage klasörü belirlenemedi"
        },
        _ => english,
    }
}

pub fn format_timestamp(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return t("unknown time").to_string();
    };
    let Ok(duration) = time.duration_since(UNIX_EPOCH) else {
        return t("unknown time").to_string();
    };
    let secs = duration.as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    tf!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC",
        "{day:02}.{month:02}.{year:04} {hour:02}:{minute:02} UTC"
    )
}

/// Howard Hinnant's civil-from-days algorithm (Euclidean proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_variants_and_fallback() {
        for tag in ["tr", "TR-tr", "tr_TR.UTF-8"] {
            assert!(is_tr(tag));
        }
        for tag in ["en", "C", "trouble", "de_DE"] {
            assert!(!is_tr(tag));
        }
        assert_eq!(translate("Move down"), "Aşağı taşı");
        assert_eq!(translate("untranslated"), "untranslated");
    }
}
