# Rust Communication

Discord benzeri, Electron'suz, tamamen **Rust** ile yazılmış hafif ve düşük gecikmeli **ses & metin sohbet** uygulaması.

## İndirme (Windows x64)

Hazır sürümü doğrudan [GitHub Releases](https://github.com/Alibaba1234s/rust-communication/releases/latest) sayfasından indirebilirsin:

- **Tek Dosya (Önerilen):** `rust-communication.exe` — kurulum gerektirmez, çift tıklayıp hemen aç.
- **Tam Paket (Sunucu dahil):** `rust-communication-windows-x64.zip` (`rust-communication.exe` + `rc-server.exe`)

## Arkadaşının Sunucusuna Nasıl Bağlanırsın?
1. `rust-communication.exe` dosyasını aç.
2. Sol şeritteki **`⚙` (Ayarlar)** düğmesine tıkla.
3. **Kullanıcı Adı**nı yaz.
4. **Sunucu (IP:Port)** kutusuna arkadaşının verdiği adresi yaz *(ör. `25.37.112.40:7890`)* ve **Bağlan**'a bas.
5. Sol listeden **`🔊 Sohbet 1`** kanalına tıklayıp konuşmaya başla!

## Özellikler
- **Gerçek Zamanlı Ses (WASAPI + UDP):** 24 kHz μ-law düşük gecikmeli ses motoru, canlı mikrofon seviye çubuğu, gürültü eşiği (VAD), mikrofon testi (kendini dinle).
- **Kişi Başı Ses Ayarı:** Ses kanalındaki herhangi bir kullanıcıya tıklayıp sesini `%0–%200` arasında ayarla.
- **Metin & Ses Kanalları:** Varsayılan kanallar ve `+` ile yeni kanal ekleme.
- **Dahili Sunucu:** Tek tıkla kendi PC'nde sunucu başlatabilir veya ayrı `rc-server.exe` (`0,9 MB`) çalıştırabilirsin.

## Kaynaktan Derleme
```bash
cargo build --release
```
