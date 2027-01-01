# mcopy yapılacaklar listesi

## Nerede kaldık?

| Alan | Güncel durum |
| --- | --- |
| Son tamamlanan iş | F05–F09 · Kopyalama kuyruğu, Türkçe ve İngilizce, hız sınırı, geçmiş ve tercihler |
| Üzerinde çalışılan görev | Yok |
| Sıradaki adım | P01 ve P03 · Ayrı makinedeki test paylaşımı hazır olduğunda ağ ölçümlerini tamamla. |
| Engel veya bekleyen karar | P01 ve P03 için ayrı bir makinede performans ölçümü yapılacak test paylaşımı gerekiyor. |

Sürüm numaraları önerilen çalışma sırasını gösterir. Önce doğrulanan hataları ele al. Sonraki aşamalarda ölçümlere ve test sonuçlarına göre öncelikleri güncelle.

| Sıra | Kapsam | Görevler |
| --- | --- | --- |
| 1 | [1.0.1](#101) · Veri kaybı ve hatalı sonuçlar | H01–H08 |
| 2 | [Riskler](#riskler) · Pano, platformlar, derleme ve güncelleme | R01–R09 |
| 3 | [1.1.0](#110) · Yeniden deneme ve performans | F01, P01–P03 |
| 4 | [1.2.0](#120) · Bütünlük, disk alanı ve kesintiden sonra devam | F02–F04 |
| 5 | [1.3.0](#130) · Kuyruk, dil ve kullanıcı tercihleri | F05–F09 |

### Takip yöntemi

1. Bir işe başlarken kimliğini ve sıradaki somut adımı üstteki tabloya yaz. Engellenirsen neyin beklendiğini belirt.
2. Alt adımlar bittikçe `[ ]` kutularını `[x]` yap. Çalışmayı bırakırken ilk açık adımı tabloya taşı.
3. Son alt adım kabul testidir. Bütün adımlar doğrulandığında ana kutuyu işaretle ve [çalışma günlüğüne](#günlük) test sonucunu, varsa commit veya PR bağlantısını ekle.
4. Her sürümden önce [ortak kontrolleri](#kontroller) uygula. Çalıştırılamayan testleri ve kalan riskleri günlüğe yaz.

## 1.0.1

**Hedef** — Kaynak içeriğini korumak, eksik kopyaları doğru bildirmek ve panodaki seçimlerin kaybolmasını önlemek. Aşağıdaki sekiz hata Windows’ta yeniden üretildi. Kabul testlerinde geçici klasörler ve yalıtılmış pano depoları kullan.

### Önce kaynak verisini ve işlem sonucunu koru

- [x] **H01 · Kritik · Kaynak klasörün kendi içine kopyalanmasını engelle** · [Komutlar](src/cli/commands.rs) · [Yol denetimi](src/clipboard/mod.rs) · [CLI testleri](tests/cli_conflicts.rs)
  - [x] Geçici dizinde `tree/a` içine `top`, `tree/sub/tree/a` içine `original_nested` yaz. `mcopy tree tree/sub -j 1 --no-progress` çalıştığında ikinci içeriğin değiştiğini gösteren bir regresyon testi ekle.
  - [x] `run_legacy` ve `run_paste` için ortak hedef doğrulaması kullan. Denetimi klasör oluşturmadan, yazma iznini sınamadan ve kopya planını çıkarmadan önce çalıştır.
  - [x] Eksik hedefleri en yakın mevcut üst dizinden çöz. `..` ve sembolik bağlantı üzerinden kaynak ağacına dönen yolları da denetle. Çoklu seçimde her kaynağı kontrol et.
  - [x] Bir kaynağın çıktı yolunun başka bir seçili dosyayı veya dizini kapsadığı durumları seçim sırasından bağımsız olarak reddet.
  - [x] **Kabul** — Kaynağın kendisi ve mevcut veya eksik alt dizinleri hedef olduğunda işlem reddediliyor. İki özgün içerik de değişmiyor, yeni dizin oluşmuyor. Kaynağı üst dizinine yapıştırmak hâlâ `- Copy` adlı kopya oluşturuyor.

- [x] **H02 · Yüksek · Eksik kopyanın başarı bildirmesini önle** · [Motor](src/copy/mod.rs) · [Komutlar](src/cli/commands.rs) · [Pencere](src/ui/progress/mod.rs) · [İşlem testleri](tests/paste_lifecycle.rs)
  - [x] İki dosyadan birini okumaya kilitle. Ayrıca tek dosyanın hedefte aynı adlı klasörle çakıştığı durumu sına. Her iki testi ilerleme göstergesi açıkken ve `--no-progress` ile çalıştır.
  - [x] Motorun kopyalanan, bilinçli atlanan, başarısız olan ve iptal edilen öğeleri ayrı bildiren bir sonuç döndürmesini sağla. İlerleme dinleyicisi olmadan da sonuç alınabilsin.
  - [x] CLI çıkış kodunu, hata özetini, pencere başlığını ve pano tüketme kararını bu sonuçtan üret. `report_paste_error` ile bildirilen retleri ve iptali de kapsa.
  - [x] [Pencere durumunu](src/ui/progress/state.rs) ve [kullanım belgesini](README.md) güncelle. `tests/paste_lifecycle.rs` içindeki `settle` yardımcısının üretim kodundaki kararı doğrudan sınamasını sağla.
  - [x] **Kabul** — Sağlam dosya kopyalanıyor. Hata veya ret durumunda çıkış kodu sıfırdan farklı, başlık ve hata sayısı doğru. İptal ve kısmi hata seçimi koruyor. Kullanıcının seçtiği `skip` hata sayılmıyor.

### Pano, eşzamanlılık ve ağ yolları

- [x] **H03 · Yüksek · Yapıştırma sırasında eklenen öğeleri koru** · [Oturum](src/clipboard/state.rs) · [Yapıştırma](src/clipboard/mod.rs)
  - [x] A ile yapıştırmayı başlat. İki saniyelik oturum penceresinde `--append` ile B’yi ekle. A’nın tamamlanmasını beklemeden B’nin aynı oturuma girdiğini testte göster.
  - [x] Başlangıçta işleme alınan seçimi sabitle. `consume` sırasında kilit altında yalnızca bu seçimi tüket. Sonradan gelen eklemeleri ve tamamen yeni bir oturumu koru.
  - [x] **Kabul** — İlk işlem yalnızca A’yı kopyalıyor. Başarıdan sonra yalnızca B hazır kalıyor. İptal veya hata durumunda iki öğe de korunuyor. Bağımsız yeni seçim eski işlem tarafından silinmiyor.

- [x] **H04 · Yüksek · Uzun kopyalamalarda tek yapıştırma kilidini koru** · [Kilit yönetimi](src/clipboard/state.rs)
  - [x] İlk işlem kilidi tutarken testte kilit dosyasını 3.700 saniye yaşlandır. İkinci sürecin aynı anda kilit alabildiğini göster.
  - [x] Kilidi açık dosya tanıtıcısıyla işlem boyunca tut. Süreç kapandığında işletim sisteminin kilidi bırakmasını sağla. Eski bir kilit sahibinin sonraki sahibin kilidini kaldırmasını engelle.
  - [x] Aynı kilit yardımcısını kullanan pano yazma ve hata penceresi işlemlerinin birbirinden bağımsız kaldığını doğrula. Kilit alma hatalarını “başka işlem çalışıyor” durumundan ayır.
  - [x] **Kabul** — İlk işlem canlıyken ikinci süreç bekletiliyor veya reddediliyor. Normal kapanma ve beklenmedik sonlanma sonrasında yeni işlem kilidi alabiliyor. Üçüncü süreç aktif kilidi aşamıyor.

- [x] **H05 · Yüksek · Windows ağ yollarını mutlak tut** · [Yol işlemleri](src/util/path.rs) · [Pano kaydı](src/clipboard/state.rs)
  - [x] `\\?\UNC\server\share\dir` girdisinin `UNC\server\share\dir` biçiminde göreli yola dönüştüğünü birim testine ekle.
  - [x] Dosya işlemlerinde özgün yolu koru. Görüntüleme için sadeleştirirken UNC ağ yollarını ve sürücü yollarını ayrı işle.
  - [x] Normal ve uzun UNC yollarının, uzun sürücü yollarının ve sürücü köklerinin pano kaydında mutlak kaldığını doğrula. Yerel uzun yol biçimini depodan yeniden oku.
  - [x] **Kabul** — Gerçek bir test paylaşımında kaynak ve hedef yönlerini ayrı ayrı dene. [SMB testini](scripts/test-smb.ps1) Docker ile veya `-Share` vererek iki Windows yapılandırmasında çalıştır.

### Çakışmalar, dosya özellikleri ve temizleme

- [x] **H06 · Orta · Klasör çakışmasında sağlam dosyaları kopyalamaya devam et** · [Dizin hazırlığı](src/copy/directories.rs) · [Çakışmalar](src/copy/conflict.rs)
  - [x] Kaynakta `project/nested/a.txt` ile `project/sibling.txt` oluştur. Hedefte `project/nested` adında normal bir dosya bulunsun. Ters tür çakışmasını da test et.
  - [x] Dizinleri üstten alta hazırlarken tür çakışmalarını belirle. `skip` yalnızca ilgili dalı atlasın. `rename` tüm alt ağacı yeni ada taşısın.
  - [x] `overwrite` ve `ask` için tür değişiminde uygulanacak davranışı belirle ve belgele. Açık karar olmadan mevcut klasörü veya dosyayı silme.
  - [x] İç içe klasörlerde çakışma yanıtı beklenirken iptal et. Hazırlanan üst dizinin tamamlananlara, başlanmayan işlerin iptallere eklendiğini doğrula.
  - [x] **Kabul** — Çakışmayan `sibling.txt` kopyalanıyor. Her seçenek için hedef içeriği ve H02 sonuç sayıları kararlaştırılan davranışla eşleşiyor.

- [x] **H07 · Orta · Salt okunur büyük dosyalarda değişiklik zamanını koru** · [Dosya yazma](src/copy/mod.rs)
  - [x] Aynı eski zaman damgasıyla 1 KiB ve 4 MiB boyutlarında salt okunur iki dosya kopyalayan Windows testi yaz.
  - [x] Açık dosya üzerinden önce değişiklik zamanını, ardından izinleri uygula. Üstveri yazılamadığında kullanıcıya nasıl bildirileceğini belirle.
  - [x] **Kabul** — 4 MiB eşiğinin bir bayt altında, tam eşikte ve bir bayt üstünde içerik, değişiklik zamanı ve salt okunur özniteliği korunuyor.

- [x] **H08 · Orta · Silinemeyen pano kaydını temizlenmiş gösterme** · [Depo](src/clipboard/state.rs) · [Pano komutları](src/clipboard/mod.rs)
  - [x] Geçici depoda `payload.v3` dosyasını silmeye izin vermeyen bir tanıtıcıyla açık tut. `clear` ve `consume` sonuçlarını sına.
  - [x] Silme hatalarından yalnızca `NotFound` durumunu başarı kabul et. Diğer hataları çağırana ilet. Menü görünürlüğünü diskte kalan durumla eşitle.
  - [x] **Kabul** — Kilitliyken temizleme hatası görünür ve seçim korunur. Kilit kalkınca temizleme başarılı olur. Zaten boş bir depoyu temizlemek hata üretmez.

## Riskler

Bu bölümdeki maddeler kod incelemesinden geliyor. Önce ilgili ortamda davranışı doğrula. Değişiklik gerekmiyorsa deneme sonucunu ve kapatma gerekçesini günlüğe ekle.

### Kullanıcı verisi ve iptal davranışı

- [x] **R01 · Sistem panosunda daha yeni içeriği koru** · [Pano yayını](src/clipboard/mod.rs)
  - [x] Uzun bir aktarıma başla ve aktarım sürerken başka bir uygulamadan metin kopyalanmasını taklit et.
  - [x] mcopy oturumunu temizleme ve menüyü güncelleme işlemlerini sistem panosuna metin yazma işleminden ayır. Bu ayrım H03 ve H08 kapsamında yapıldı.
  - [x] **Kabul** — Aktarım bittiğinde yeni metin sistem panosunda, H03 kapsamında sonradan eklenen seçim de mcopy’de kalıyor.

- [x] **R02 · Geçici erişim kaybında seçimi sakla** · [Kaynak doğrulama](src/clipboard/state.rs) · [Hata sınıfları](src/copy/error.rs)
  - [x] Silinmiş dosya, erişim reddi ve bağlantısı kopmuş ağ paylaşımı durumlarını ayrı test et.
  - [x] `exists()` ile bütün hataları kayıp dosyaya dönüştüren denetimi değiştir. Geçici sorunları kullanıcıya bildir ve yeniden denenecek öğeleri koru.
  - [x] **Kabul** — Erişim geri geldiğinde aynı seçim yeniden kullanılabiliyor. Gerçekten silinen öğeler ayıklanıyor ve ulaşılabilen dosyalar işleniyor.

- [x] **R03 · Hazırlık aşamasında iptale yanıt ver** · [Tarama](src/copy/walk.rs) · [Denetleyici](src/copy/controller.rs) · [Yapıştırma](src/cli/commands.rs)
  - [x] Geniş klasör ağacında tarama ve dizin hazırlığı sırasında iptal isteğinden durmaya kadar geçen süreyi ölç.
  - [x] Klasör ve girdi döngülerine iptal denetimi ekle. Yeni işler başlatmayı durdur ve çalışan dosya sistemi çağrılarını güvenle sonuçlandır.
  - [x] **Kabul** — İptal sonrasında yeni dal taranmıyor, dosya kopyalama başlamıyor, pencere iptali bildiriyor ve seçim korunuyor. Önceki ve yeni süreleri kaydet.

- [x] **R04 · Sembolik bağlantıların kopyalanma kuralını netleştir** · [Seçim](src/clipboard/mod.rs) · [Tarama](src/copy/walk.rs)
  - [x] Doğrudan seçilmiş bağlantı ile klasör içindeki bağlantının davranışını karşılaştır. Dosya, dizin, göreli hedef ve kopuk bağlantıyı kapsa.
  - [x] Bağlantının hangi durumda korunacağını veya hedefinin izleneceğini belirle. CLI ve sağ tık davranışını [README](README.md) içinde açıkla.
  - [x] **Kabul** — İki giriş noktasında da belgelenen sonuç elde ediliyor. Döngüsel bağlantı taramayı kilitlemiyor ve H01 koruması sürüyor.

### Platformlar ve bakım

- [x] **R05 · Linux ve macOS menü testlerini yalıt** · [Entegrasyon testleri](tests/shell_integration.rs) · [Platform erişimi](src/platform/mod.rs)
  - [x] Kurulum kökünü testte geçici bir dizine yönlendir. Gerçek kullanıcı profiline yazan testleri yalıtım sağlanana kadar ayrı bir test hesabında çalıştır.
  - [x] Önceden kurulu menüleri, testin hata ile kesilmesini ve geri yüklemeyi sına. [Doğrulama belgesini](docs/VALIDATION.md) güncelle.
  - [x] **Kabul** — Kullanıcının mevcut menü dosyaları ve uygulama yolları değişmiyor. Windows kayıt defteri testlerinin yalıtımı korunuyor.

- [x] **R06 · Taşınmış veya eksik menü kaydını onar** · [Platformlar](src/platform/mod.rs) · [Linux](src/platform/linux.rs) · [Başlatma](src/cli/commands.rs)
  - [x] Aynı sürümdeki AppImage dosyasını farklı bir kalıcı konuma taşı ve bir menü dosyasını eksilterek başlatmayı dene.
  - [x] Standart kurulumlarda sürümle birlikte kayıtlı uygulama yolunu ve gerekli dosyaları kontrol et. Onarımdan sonra yapıştırma görünürlüğünü eşitle.
  - [x] **Kabul** — Menü doğru uygulamayı açıyor, bekleyen seçim korunuyor ve tekrar başlatmada yinelenen kayıt oluşmuyor. Store kaydını paket yönetmeye devam ediyor.

- [x] **R07 · Güncelleme sorgusu ile paket indirme sürelerini ayır** · [HTTP istemcisi](src/update/github.rs) · [İndirme](src/update/mod.rs)
  - [x] Altı saniyeyi aşan fakat düzenli veri gönderen yerel test sunucusuyla mevcut davranışı ölç. [reqwest zaman aşımı kapsamını](https://docs.rs/reqwest/0.12.28/reqwest/struct.ClientBuilder.html#method.timeout) dikkate al.
  - [x] Sürüm sorgusunu kısa tut. Paket indirmesinde bağlantı kurma ve veri bekleme sınırlarını ayrı yönet.
  - [x] **Kabul** — İlerleyen yavaş indirme tamamlanıyor, takılan bağlantı sonlanıyor. Yarım kalan veya doğrulanamayan paket kurulmadan temizleniyor. Store derlemesi GitHub’a istek göndermiyor.

- [x] **R08 · Bildirilen en düşük Rust sürümünü doğrula** · [Cargo.toml](Cargo.toml) · [CI](.github/workflows/ci.yml)
  - [x] Bildirilen Rust 1.85 ile kilit dosyasını kullanarak derlemeyi dene. [Yol](src/util/path.rs) ve [kilit](src/clipboard/state.rs) kodundaki zincirli `let` koşullarını kontrol et. [Rust 1.88 sürüm notları](https://blog.rust-lang.org/2025/06/26/Rust-1.88.0/#let-chains)
  - [x] 1.85 desteği korunacaksa uyumsuz kullanımları değiştir. Aksi durumda derlenebildiği kanıtlanan en düşük sürümü bildir.
  - [x] **Kabul** — CI hem bildirilen en düşük sürümü hem güncel kararlı Rust sürümünü denetliyor. Derleme belgesi ile `Cargo.toml` tutarlı.

- [x] **R09 · Bağımlılık uyumluluk uyarısını izle** · [Kilit dosyası](Cargo.lock)
  - [x] `cargo tree --locked -i proc-macro-error2` ve `cargo report future-incompatibilities` çıktılarında GPUI üzerinden gelen `proc-macro-error2 2.0.1` uyarısını incele.
  - [x] Uyumlu bir bağımlılık güncellemesini ayrı olarak dene. Henüz çözüm yoksa takip edilecek bağımlılığı ve tekrar deneme koşulunu günlüğe yaz.
  - [x] **Kabul** — İlgili uyarı giderildi ve her iki Windows yapılandırmasının testleri geçiyor. Bekleyen bir bağımlılık varsa görevi açık bırak.

## 1.1.0

**Hedef** — Küçük bir hata yüzünden büyük aktarımı tekrarlamayı önlemek ve yoğun iş yüklerinde performansı ölçerek iyileştirmek.

- [x] **F01 · Yalnızca başarısız öğeleri yeniden dene** · H02, H06 ve R02 sonrasında · [İlerleme penceresi](src/ui/progress/mod.rs)
  - [x] Başarısız öğeler için kaynak, hedef ve hata nedenini işlem sonucunda tut. Kullanıcının bilerek atladığı öğeleri ayır.
  - [x] Hata özetine ayrıntılı liste ve “Yalnızca başarısızları yeniden dene” eylemi ekle. Yeniden denemeden önce hedefteki değişiklikleri kontrol et.
  - [x] **Kabul** — Bir başarılı, bir kilitli ve bir atlanmış dosya içeren testte kilit kalkınca yalnızca başarısız dosya yazılıyor. Başarılı dosya için yeniden çakışma sorulmuyor.

- [ ] **P01 · Tekrarlanabilir performans ölçümü oluştur** · [Kopyalama motoru](src/copy/mod.rs)
  - [x] Çok sayıda küçük dosya, az sayıda büyük dosya ve derin dizinler için tekrar üretilebilir örnekler hazırla. SSD ve HDD sonuçlarını ayrı kaydet.
  - [ ] Ağ paylaşımında aynı ölçümleri tekrarla.
  - [x] İlk dosyaya kadar geçen süreyi, en yüksek bellek kullanımını, aktarım hızını ve iptal gecikmesini aynı koşullarda birden fazla kez ölç.
  - [x] **Kabul** — Deneme komutları, veri boyutları, ortam, `-j` değeri ve başlangıç ölçümleri kayıtlı. P02 ve P03 için kıyaslama yapılabiliyor.

- [x] **P02 · Çok büyük klasörlerde bellek kullanımını sınırla** · P01 ve R03 sonrasında · [Tarama](src/copy/walk.rs) · [Planlama](src/cli/commands.rs)
  - [x] Tüm öğeleri belleğe alan planı, tarayıcının sınırlı bir kuyruğa iş gönderdiği bir prototiple karşılaştır.
  - [x] Toplam henüz bilinmiyorken ilerlemeyi anlaşılır göster. Boş klasörleri, önceden çözülen çakışmaları, duraklatmayı ve iptali koru.
  - [x] **Kabul** — Aynı ağaçta içerik ve hata sayıları eşleşiyor. En yüksek bellek ve ilk dosyaya kadar geçen süre P01 ile karşılaştırıldı. Seçilen yaklaşımı sonuçlarıyla kaydet.

- [ ] **P03 · Eşzamanlılığı depolama ortamına göre ayarla** · P01 sonrasında · [İşçi sayısı](src/util/path.rs) · [Dizinler](src/copy/walk.rs)
  - [x] Tarama, dizin oluşturma ve kopyalamanın toplam eşzamanlılığını ölç. Çoklu kaynaklarda aynı anda açılan dosya sayısını izle.
  - [x] Açıkça verilen `-j` sınırını tüm aşamalarda uygula. Otomatik modda farklı işçi sayılarını ve ölçümlere dayalı uyarlamayı karşılaştır.
  - [x] Beş kaynağın işçi ve dosya sayılarını sına. Sabit ve otomatik modların SSD ve HDD sonuçlarını kaydet.
  - [ ] **Kabul** — `-j 1` ve `-j 4` sınırları testlerle doğrulandı. Otomatik mod seçiminin SSD, HDD ve ağ sonuçlarına etkisi kayıtlı.

## 1.2.0

**Hedef** — Eksik alanı erken bildirmek, kopyanın doğruluğunu sınamak ve yarıda kalan aktarımı güvenle sürdürmek.

- [x] **F02 · İsteğe bağlı dosya bütünlüğü denetimi ekle** · H02 sonrasında
  - [x] CLI ve pencere için doğrulama seçeneğini tasarla. Kaynağın aktarım sırasında değişmesiyle hedef içeriğinin bozulmasını ayrı bildir.
  - [x] Kaynak ile yazılan dosyanın içerik özetlerini karşılaştır. Üzerine yazarken mevcut hedefi doğrulama başarıyla bitene kadar koru.
  - [x] **Kabul** — Aynı boyutta fakat içeriği farklı bir test dosyası hatalı sayılıyor. Eski hedef korunuyor ve hata F01 listesinde görünüyor.

- [x] **F03 · Hedefteki boş alanı kontrol et** · H06 ve P02 ile uyumlu çalışmalı
  - [x] Atlanan dosyaları, geçici kopyaları ve üzerine yazma sırasında gereken ek alanı hesaba kat. Toplam henüz bilinmiyorsa tahminin sınırını belirt.
  - [x] Yetersiz alanı erken bildir. Alanı ölçülemeyen paylaşımları ve işlem sırasında dolan diski ayrı ele al.
  - [x] **Kabul** — Yeterli, yetersiz ve bilinmeyen kapasite testleri geçiyor. Yazma sırasında disk dolarsa eski hedef korunuyor ve eksik kopya başarı sayılmıyor.

- [x] **F04 · Kesintiden sonra kopyalamayı sürdür** · F02 ve F03 sonrasında
  - [x] İşlem planını, tamamlanmış öğeleri ve güvenle yazılmış bölümleri kullanıcıya özel bir kayıtta sakla. İptal ile beklenmedik kapanmayı ayır.
  - [x] Yeniden açılışta kaynağın, hedefin ve geçici dosyanın tutarlılığını kontrol et. Kullanıcıya devam etme, baştan başlama ve yarım işi temizleme seçeneklerini sun.
  - [x] **Kabul** — Test süreci aktarım ortasında sonlandırılıp yeniden başlatıldığında çıktı kaynağa eşit. Değişmiş dosyada körlemesine devam edilmiyor. Tamamlanan dosyalar tekrar yazılmıyor.

## 1.3.0

**Hedef** — Birden fazla işi yönetmek ve kullanıcı tercihlerini uygulamak.

- [x] **F05 · Kopyalama kuyruğu ekle** · H03, H04 ve F04 sonrasında
  - [x] Her işin kaynaklarını, hedefini ve çakışma kararlarını ayrı sakla. Aktif iş sırasında gelen yeni işin kuyruğa eklenmesini kullanıcıya göster.
  - [x] Bekleyen işleri sıralama ve kaldırma, aktif işi duraklatma ve iptal etme eylemlerini ekle. Aynı anda tek yapıştırma çalıştır.
  - [x] **Kabul** — Üç işten ikincisini kaldırmak birinci ve üçüncü işin dosyalarını, sırasını veya pano durumunu bozmuyor.

- [x] **F06 · Türkçe ve çoklu dil desteği ekle**
  - [x] CLI, pencere, hata, çakışma ve menü metinlerini derle. Türkçe ve İngilizce karşılıklarını oluştur.
  - [x] Sistem dilini algıla, elle seçimi destekle ve eksik çeviriler için varsayılan dili kullan.
  - [x] **Kabul** — Her iki dilde uzun metinler, Türkçe karakterler, sayılar ve süreler doğru görünüyor. Mevcut CLI komutları çalışıyor.

- [x] **F07 · Aktarım hızını sınırlama seçeneği ekle** · P03 sonrasında
  - [x] Hız birimini ve sınırsız modu tanımla. Sınırı tüm çalışanların toplam aktarımına uygula.
  - [x] Çalışan işte sınırı değiştirmeyi, duraklatmayı ve iptali destekle.
  - [x] **Kabul** — Tek ve çok işçili ölçümlerde toplam hız seçilen sınıra uyuyor. Bekleyen işler iptal isteğine yanıt veriyor.

- [x] **F08 · Kopyalama geçmişini isteğe bağlı tut**
  - [x] Saklanacak alanları ve saklama süresini belirle. Kullanıcıya dosya yollarının kaydedilip kaydedilmediğini göster.
  - [x] Geçmişi görüntüleme, kapatma ve silme seçenekleri ekle. [Gizlilik belgesini](docs/PRIVACY.md) güncelle.
  - [x] **Kabul** — Geçmiş kapalıyken yeni kayıt oluşmuyor. Temizleme, kaynakları veya aktif kuyruğu etkilemiyor.

- [x] **F09 · Kullanıcı tercihlerini sakla**
  - [x] Dil, hız sınırı, doğrulama ve geçmiş seçeneklerini kullanıcıya özel ayarlarda birleştir. Komut satırı seçeneklerinin önceliğini belgele.
  - [x] Varsayılanlara dönmeyi, eksik ayarları ve eski veya bozuk ayar dosyasını yönet.
  - [x] **Kabul** — Seçimler yeniden başlatmada korunuyor. Tek seferlik CLI seçimi kalıcı ayarı değiştirmiyor. Bozuk ayarlar uygulamanın açılmasını engellemiyor.

## Kontroller

Her sürüm için sonuçları [günlüğe](#günlük) ayrı satır olarak ekle. Menü testlerinin [yalıtımını](docs/VALIDATION.md#reproducing-the-automated-coverage) koru.

### Otomatik denetimler

Windows, macOS ve Linux için [CI](.github/workflows/ci.yml) ile aynı temel komutları çalıştır.

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Windows’ta Microsoft Store yapılandırmasını ayrıca denetle.

```powershell
cargo clippy --all-targets --locked --features microsoft-store -- -D warnings
cargo test --locked --features microsoft-store
```

### Sürüm öncesi doğrulama

1. Değişen davranışların regresyon testlerini çalıştır. H01 ve H02 için dosya içeriklerini ve komutun çıkış kodunu birlikte kontrol et.
2. Üzerine yazma iptalinde eski hedefin korunduğunu, çakışma penceresi kapatılınca öğenin atlandığını ve kısmi hatada seçimin kaldığını doğrula.
3. [Platform kontrol listesinden](docs/VALIDATION.md) etkilenen satırları gerçek masaüstünde dene. Windows’ta kurulu MSIX ve Explorer, macOS’ta Finder, Linux’ta Nautilus ve Dolphin sonuçlarını ayır.
4. Değişen seçenekleri [README](README.md) ve [sürüm notlarına](CHANGELOG.md) işle. [Paketleme akışını](.github/workflows/release.yml) ve ilgili platform paketlerini kontrol et.

## Günlük

Yeni kayıtları en üste ekle. Tarih veya commit, görev kimliği, doğrulama sonucu ve sonraki adımı belirt.

| Tarih veya commit | Görev | Yapılan ve doğrulanan | Sonraki adım veya engel |
| --- | --- | --- | --- |
| 2026-12-31 | F05–F09 | Windows’ta üç yapıştırma penceresiyle sıralama, ikinci işi kaldırma, yeni pano seçimini koruma ve duraklatırken hız değiştirme doğrulandı. İlk ve üçüncü çıktılar kaynaklarla eşleşti. 1 MiB/sn sınırında 1 MiB aktarım tek işçiyle 1,14 sn, dört işçiyle 1,04 sn sürdü. Uzun yollarda iki dil, çakışmayı kapatma, atlama ve iki dosyayı koruma denendi. Kalıcı tercihler, tek seferlik seçenekler, bozuk ayarlar ve dosya yolu içermeyen geçmişin saklama sınırları ile temizlenmesi test edildi. | P01 ve P03 ağ ölçümleri bekliyor. |
| 2026-12-31 | 1.3.0 kontrolleri | Windows’ta biçim, iki Clippy denetimi, standart 266 ve Store 224 test geçti. İki Explorer DLL’i derlendi ve üçer menü komutunun COM testi geçti. | Bu çalıştırmada `MCOPY_TEST_SHARE` tanımlı olmadığı için UNC testi iki yapıda da atlandı. Kurulu MSIX ve Explorer menüleri, macOS ve Linux masaüstü sınamaları bekliyor. |
| 2026-12-30 | H05 | Windows SMB ve Docker Samba üzerinde iki Windows yapılandırmasıyla gidiş dönüş testi geçti. Normal UNC yolunda doğrudan kopyalama, uzun UNC biçiminde Türkçe dosya adıyla `--verify` denendi. İki yönde de içerik doğrulandı. Docker testi iki kez çalıştırıldı ve her seferinde eşleme ile konteyner kaldırıldı. | P01 ve P03 için fiziksel ağ performansı ayrıca ölçülecek. |
| 2026-12-30 | R08–R09 | GPUI 0.3 ile StackSafe yaması kaldırıldı. Rust 1.99.1, GPUI makrosundaki `trim_prefix` çağrısını derleyemedi. Rust 1.101.0 ile Windows’ta biçim, iki Clippy denetimi, standart 233 ve Store 194 test geçti. Çakışma sırasında iptal, öğeyi atladı ve iki pencere de kapandı. | H05 için yazılabilir ağ paylaşımı yoktu. Linux ve macOS denetimleri CI’da. |
| 2026-12-30 | F04 | Alt süreç 4 MiB güvenli yazımdan sonra sonlandırıldı. İlk dosya değişmedi, ikinci dosyada kalan 128 bayt yazıldı. Kaynak, hedef ve geçici dosya değişiklikleri reddedildi. İptal, baştan başlama ve temizleme geçti. Windows’ta standart 232 ve Store 194 test, biçim ve Clippy denetimleri geçti. H05, kurulu paket ve gerçek masaüstü denemeleri yapılmadı. | F05 · Kopyalama kuyruğu ekle. |
| 2026-12-30 | P03 | Beş eşzamanlı kaynakta -j 1 ve -j 4 sınırları doğrulandı. Açık veri dosyası tepe sayıları 2 ve 8. [SSD ve HDD kıyaslaması](docs/PERFORMANCE.md) kaydedildi. Ağ ölçümü bekliyor. | F04 · Kesintiden sonra kopyalamayı sürdür. |
| 2026-12-30 | P02 | Windows’ta 185 test ve Clippy geçti. 128 öğelik paketlerle boş klasörler, çakışma kararları ve hata sayıları eşleşti. SSD’de küçük dosyalarda ilk tamamlanma ortancası 168 ms’den 13 ms’ye düştü. [Sonuçlar](docs/PERFORMANCE.md). | P03 · Eşzamanlılığı depolama ortamına göre ayarla. |
| 2026-12-30 | P01 | [Ölçüm aracı](examples/measure.rs) ve [18 yerel deneme](docs/PERFORMANCE.md) hazır. SSD ve HDD ölçüldü, Clippy geçti. Ağ paylaşımı bağlı olmadığı için ağ ölçümü açık. | P02 · Çok büyük klasörlerde bellek kullanımını sınırla. |
| 2026-12-30 | F03 | Windows’ta 184 test ve Clippy geçti. Tam sınır, eksik alan, ölçülemeyen paylaşım, atlama ve yazma başladıktan sonra benzetilen disk dolması sınandı. Eski hedef korundu. | P01 · Tekrarlanabilir performans ölçümü oluştur. |
| 2026-12-28 | F02 | Windows’ta 175 test ve Clippy geçti. Aynı uzunluktaki kaynak değişimi ve geçici çıktı bozukluğu ayrı sınıflandırıldı. Eski hedef korundu, yalnızca hatalı dosya yeniden denendi. CLI’da boş ve küçük dosyalar doğrulandı. | F03 · Geçici dosya ve atlama kararlarını alan hesabına kat. |
| 2026-12-28 | F01 | Windows’ta 198 test ve Clippy geçti. Kilit kalkınca yalnızca başarısız dosya yazıldı. Düzenlenmiş başarılı çıktı ve bilerek atlanan dosya korundu. Sonradan oluşan çakışma tekrar değerlendirildi. | F02 · Kaynak değişimini ve bozuk çıktıyı ayır. |
| 2026-12-28 | R09 | `cargo tree` ve `cargo report future-incompatibilities` ile E0365, GPUI 0.2.2 → StackSafe 0.1.4 → proc-macro-error2 2.0.1 zincirinde doğrulandı. Uyumlu güncelleme bulunmadı. Ayrı GPUI 0.3 denemesi pencere API’sinde değişiklik gerektirdi. Geçici uyumluluk katmanı aynı çağrıları üreten yayımlanmış 1.0.3 makrosunu kullandı. İki Windows yapısında da `--future-incompat-report` sıfır bağımlılık bildirdi. | GPUI, StackSafe 0.1’i bıraktığında yerel Cargo yamasını kaldır ve testleri tekrarla. |
| 2026-12-28 | R08 | Rust 1.85.0 kilitli derlemede `ar_archive_writer 0.5.1` içindeki zincirli `let` koşullarında E0658 verdi. Projedeki yol kodu da bu sözdizimini kullanıyor. Rust 1.88.0 ile Windows’ta iki yapılandırmanın `check --all-targets` ve `build` denetimleri, Linux’ta menü testleri ve AppImage derlemesi geçti. | CI, Windows’ta iki yapılandırmayı 1.88.0 ile denetliyor. Üç platformda kararlı Rust testleri sürüyor. |
| 2026-12-28 | R07 | Saniyede bir bayt gönderen yerel sunucuda eski istemci 6,03 saniyede durdu. Yeni indirme 7,06 saniyede doğrulandı. Sorgu toplam 6 saniye, indirme bağlantısı 10 saniye ve her veri bekleme süresi 30 saniye ile sınırlı. Takılan paket ve sağlama toplamı istekleri kısa test zaman aşımıyla sonlandı. Hatalı paket temizlendi, önceki dosya korundu. | Store yapısı güncelleme modülünü derlemiyor. Canlı kurulum yapılmadı. |
| 2026-12-28 | R06 | Ubuntu’da mevcut 1.0.0 AppImage taşındığında kayıt eski yolu gösterdi. Yeni derlenen aynı sürümle [paket testi](scripts/test-appimage-menus.sh) geçti. Taşınma ve eksik Nautilus betiği onarıldı. Seçim ve iki Dolphin komutu tekrar açılışta korundu. Windows’ta eksik komut anahtarı ve bekleyen seçim de doğrulandı. | Gerçek Explorer, Finder, Nautilus ve Dolphin arayüzleri sürüm öncesi doğrulanmalı. |
| 2026-12-28 | R05 | Linux’ta geçici kullanıcı dizinleriyle 11, Windows’ta yalıtılmış kayıt defteriyle 12 menü testi geçti. Alt süreç hata verdiğinde üst profil değişmedi. macOS hedefinde menü ve test kodu tür denetiminden geçti. Finder dosya işlemleri WSL’de 10 testle sınandı, plist dosyaları Python `plistlib` ile okundu. | Gerçek macOS ve `plutil` bu makinede çalıştırılmadı. |
| 2026-12-28 | R05–R09 son kontrolleri | Windows x64, Rust 1.101.0 ile biçim ve iki Clippy denetimi geçti. Standart yapıda 218, Store özelliğiyle 180 test geçti. Cargo ayrıca aynı ana sayfa ve depo adresini, Store’da kullanılmayan bazı bağımlılıkları bildirdi. | F01 · Başarısız öğeleri ayır. H05 için gerçek ağ paylaşımı testi iki yapıda da kullanıcı isteğiyle beklemede. |
| 2026-12-27 | R04 | Windows’ta ilk denemede altı bağlantıdan dördü seçilebildi. Düzeltmeden sonra altısı da bağlantı olarak korundu. Gerçek CLI ve yalıtılmış sağ tık seçim akışıyla göreli, mutlak, kopuk ve döngüsel bağlantılar sınandı. Biçim ve iki Clippy denetimi geçti. Standart yapıda 212, Store özelliğiyle 180 test geçti. İkisinde de yalnızca H05 atlandı. | R05 · Linux ve macOS menü testlerini gerçek kullanıcı profilinden ayır. |
| `6759e9e` | R03 | 128 alt dizin ve 1.024 dosya ile ilk bekleme anında iptal istendi. Üç yerel denemenin ortanca süresi taramada 23,30 ms’den 0,39 ms’ye, dizin hazırlığında 10,26 ms’den 0,92 ms’ye indi. Tarama artık 1.153 öğe yerine sıfır öğe döndürüyor. Pencere durumu ve seçim doğrulandı. 210 test ve Clippy geçti. | R04 · Doğrudan ve klasör içinde seçilen sembolik bağlantıları karşılaştır. |
| `ce08d37` | R02 | 207 test geçti. Silinen öğe kalıcı olarak ayıklandı. Erişim reddi ve kopmuş ağ paylaşımı hata kodlarıyla taklit edildi. Aynı seçim erişim geri gelince kullanılabildi. Erişilebilir öğeler kopyalandı. | R03 · Geniş bir ağaçta tarama ve dizin hazırlığı iptal sürelerini ölç. |
| `f5f6cf6` | R01 | 5 MiB aktarımın ilk parçasında ikinci seçim eklendi ve başka uygulamanın metin kopyalaması taklit edildi. Yapıştırma ve temizleme metni değiştirmedi. İkinci seçim yapıştırma sonrası kaldı. Yalıtılmış pano ile 174 test geçti. | R02 · Silinen ve geçici olarak erişilemeyen kaynakları ayır. |
| 2026-12-27 | H01–H08 son kontrolleri | Windows x64 üzerinde biçim kontrolü ve iki Clippy denetimi geçti. Standart yapılandırmada 202, `microsoft-store` ile 170 test geçti. İkisinde de sadece `unc_copy_round_trip` atlandı. Bağımlılık uyarısı R09’da izleniyor. | R01 · Sistem panosunu sınamaya başla. H05 gerçek paylaşım testi ertelendi. Linux, macOS ve kurulu MSIX ile masaüstü doğrulaması yapılmadı. |
| `5d0aa56` | H02 ve H06 ek kontrol | Alt klasör çakışmasında iptal testi önce dört öğeyi de iptal saydı. Düzeltmeden sonra hazır üst klasör tamamlanan bir öğe, kalan üç öğe iptal olarak sayıldı. 179 kitaplık, çakışma ve yapıştırma testi geçti. | Windows standart ve Microsoft Store denetimleri. |
| `45b9d90` | H01 ek kontrol | İkinci kaynağın seçili klasöre veya dosyaya yazabildiği durum önce testte doğrulandı. Kaynak sırası değişse de artık işlem başlamıyor. 201 test geçti. | H02 ve H06 · Hazırlık sırasında iptal sayılarını doğrula. |
| `c199037` | H08 | Kilitli kaydı silme testi önce başarısız oldu. Silme ve okuma hataları artık bildiriliyor. Kilitliyken menü için seçim korunuyor, kilit kalkınca yeniden deneme ve boş depoyu temizleme başarılı. 200 test geçti. H05 ağ testi beklemede. | H01 · Birden çok kaynak seçildiğinde birinin diğerinin üzerine yazılmasını önle. |
| `88ff0a1` | H07 | Yeni sınır testi önce tam 4 MiB dosyada başarısız oldu. Açık dosyada tarih izinlerden önce uygulanınca 7 motor testi dahil 197 test geçti. Üstveri uyarıları günlüğe yazılıyor. | H08 · Silme ve tüketme hatalarını bildir, menü durumunu doğrula. |
| `efdad4c` | H06 | 10 CLI ve çakışma testi dahil 196 test geçti. Her iki yönde dosya ve klasör çakışmalarında atlama, yeni ad ve güvenli ret doğrulandı. H01 için nokta ve üst dizin örtüşmesi de sınandı. H05’in gerçek paylaşım testi kullanıcı isteğiyle ertelendi. | H07 · Salt okunur dosyalarda üstveri sırasını düzelt. |
| `9807417` | H05 | 191 test geçti. UNC, sürücü kökü ve uzun yol kayıtları korundu. Gerçek ağ paylaşımı bağlı olmadığı için `MCOPY_TEST_SHARE` kullanan `unc_copy_round_trip` testi beklemede. | H06 · Tür çakışmalarını ilgili alt ağaca sınırla. |
| `63bf2d1` | H04 | 188 test geçti. Ayrı işlemdeki 3.700 saniye yaşlandırılan kilit ikinci ve üçüncü girişleri engelledi. Normal ve zorla kapanışta kilit serbest kaldı. Unix kilidi yerel olarak çalıştırılmadı. | H05 · UNC yollarını koru ve pano kayıtlarını sına. |
| `81a60b7` | H03 | Seçim işlem başında sabitlendi. 12 yapıştırma testi dahil 186 test geçti. Sonradan eklenen B başarıda kaldı. İptal ve hatada A ve B birlikte korundu. | H04 · Uzun işlemler için işletim sistemi kilidi ve iki süreçli test ekle. |
| `506cbbf` | H02 | İki CLI regresyonu önce sıfır koduyla hatalı sonuç verdi. Düzeltme sonrası 185 test geçti. Kilitli dosya, tür çakışması, pencere durumu ve kısmi hata kapsandı. | H03 · Yapıştırmaya sonradan eklenen öğeleri koru. |
| `be7ef76` | H01 | Regresyon testi önce özgün içeriğin değiştiğini gösterdi. Ortak doğrulamadan sonra Windows’ta 181 test geçti. Unix bağlantı testi bu ortamda çalıştırılmadı. | H02 · Kısmi hataları motor sonucuna ve çıkış koduna taşı. |
| `0fd6558` | İlk inceleme | Windows x64, Rust 1.99.1. Biçim ve iki Clippy denetimi geçti. Standart yapıda 178, Store özellikli yapıda 146 test geçti. Ek denemelerde H01–H08 yeniden üretildi. | H01 regresyon testini yaz. Grafik arayüz, kurulu MSIX, gerçek ağ paylaşımı, canlı güncelleme, Linux ve macOS henüz sınanmadı. |
