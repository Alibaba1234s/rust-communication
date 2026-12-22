# Rust Communication (v0.3.0)

Discord benzeri, Electron'suz, tamamen **Rust** ile yazılmış ultra hafif ve düşük gecikmeli **stüdyo kalitesinde ses & metin sohbet** uygulaması.

## İndirme (Windows x64)

Hazır sürümü doğrudan [GitHub Releases](https://github.com/Alibaba1234s/rust-communication/releases/latest) sayfasından indirebilirsin:

- **Tek Dosya (Önerilen):** `rust-communication.exe` — kurulum gerektirmez, çift tıklayıp hemen aç.
- **Tam Paket (Sunucu dahil):** `rust-communication-windows-x64.zip` (`rust-communication.exe` + `rc-server.exe`)

> **Not:** 48 kHz 16-bit stüdyo ses kalitesi için konuşan herkesin **v0.3.0+** sürümünü kullanması önerilir (eski sürümlerle de geriye dönük uyumludur).

## Arkadaşının Sunucusuna Nasıl Bağlanırsın?
1. `rust-communication.exe` dosyasını aç.
2. Sol alt profil çubuğundaki **`⚙` (Ayarlar)** düğmesine tıkla.
3. **Hesabım** veya **Profil & PP** sekmesinden görünen adını ve profil fotoğrafını (JPG/PNG/hareketli GIF) seç.
4. Sol menüdeki **Sunucu Ayarları → Davet & Bağlantı** sekmesine geç, **Sunucu Adresi** kutusuna arkadaşının verdiği adresi yaz *(ör. `25.37.112.40:7890`)* ve **Bağlan**'a bas.
5. **Ses ve Cihazlar** sekmesinden mikrofonunu ve kulaklığını seç, ardından sol listeden **`🔊 Sohbet 1`** kanalına tıklayıp konuşmaya başla!

## v0.3.0 Yenilikleri ve Özellikler
- **48 kHz 16-bit Stüdyo PCM Ses Motoru (RCV2):** Eski 8-bit μ-law cızırtısını tamamen ortadan kaldıran 48 kHz 16-bit sıkıştırmasız düşük gecikmeli (10 ms paket) ses aktarımı, 85 Hz dip uğultu + 14 kHz tıslama filtresi, yumuşak VAD kapısı, 40 ms jitter tamponu ve doğrusal örnekleme (44.1 kHz / 48 kHz tüm cihazlarla tam uyum).
- **Giriş ve Çıkış Cihazı Seçimi:** Mikrofon ve kulaklık/hoparlör seçimi, seçili çıkış cihazından gerçek zamanlı mikrofon testi.
- **Tam Pencere Kategorili Ayarlar & Ölçekleme:** Pencerenin tamamını kaplayan Discord tarzı kategorili ayarlar (`Kullanıcı Ayarları`, `Uygulama Ayarları`, `Sunucu Ayarları`) ve her ekran çözünürlüğüne tam oturan `%90–%120` arayüz ölçeği.
- **Discord Tarzı Profil Kartı:** Kapak (banner) rengi, JPG/PNG/hareketli GIF avatar, rol rozeti (`Kurucu` / `Üye`), özel durum, hakkımda yazısı, **Rust Comm Katılma** ve **Sunucuya Katılma** tarihleri, kişi başı `%0–%200` ses ayarı.
- **Çevrimiçi & Çevrimdışı Üye Listesi:** Sunucuya katılan üyeleri kalıcı olarak hatırlar; sağ panelde `ÇEVRİMİÇİ` ve `ÇEVRİMDIŞI` gruplarını ayrı ayrı gösterir.
- **Detaylı Sunucu Yönetimi:** Sunucu adı, açıklaması, ikon rengi, karşılama mesajları, AFK süresi, kanal oluşturma/düzenleme/sıralama/silme ve ses kanalı kişi limiti.

## Kaynaktan Derleme
```bash
cargo build --release
```
