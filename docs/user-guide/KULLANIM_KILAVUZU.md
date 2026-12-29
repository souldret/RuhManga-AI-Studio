# RuhManga AI Studio — Kurulum ve Kullanım Kılavuzu (`v1.0.0-rc.1`)

## 1. Sistem Gereksinimleri
- **İşletim Sistemi**: Windows 10 / Windows 11 (64-bit / x64)
- **RAM**: En az `8 GiB` (önerilen `16 GiB+`)
- **Ekran Kartı**: CPU ile tam çalışır; yerel çeviri LLM hızlandırması için NVIDIA GPU (CUDA 13 sürücüsü) desteklenir. ONNX görsel modelleri için CUDA hızlandırması sistemde `cudnn64_9.dll` gerektirir; yoksa `Auto` modunda güvenli CPU fallback çalışır.
- **Sistem Bileşenleri**: Microsoft Edge WebView2 Runtime (Windows 11'de yerleşik) ve Visual C++ 2015–2022 x64 Redistributable. **Python kurulumu gerekmez.**

## 2. Kurulum Adımları
1. **Standart Kurulum**: `RuhManga-AI-Studio-v1.0.0-rc.1-windows-x64-setup.exe` dosyasını açın, dili seçin (`Türkçe`) ve kurulumu tamamlayın.
2. **Portable Sürüm**: `RuhManga-AI-Studio-v1.0.0-rc.1-windows-x64-portable.zip` arşivini yazılabilir bir klasöre çıkarın ve `ruhmanga-desktop.exe` dosyasını başlatın.

## 3. Ana Menü ve İş Akışı
- **Genel Bakış**: Donanım, runtime, font ve model hazırlık özeti.
- **Çeviri Stüdyosu**: Tek sayfa/webtoon sürükle-bırak çeviri, 4 modlu karşılaştırma ve kayıpsız dışa aktarma.
- **Görsel Editör**: Konva tabanlı etkileşimli maske boyama, kopyalama damgası, OCR/çeviri/font düzenleme, geri al/yinele ve gömülü Kalite Kontrol çubuğu.
- **Seri Kütüphanesi**: Karakter veritabanı, kilitli terim sözlüğü, çeviri hafızası ve SQLite yedekleme/geri yükleme.
- **Toplu İşlemler**: Klasör/ZIP/CBZ bölüm içe aktarma, kuyruk duraklatma/devam ettirme ve doğrulamalı dışa aktarma.
- **Kalite Kontrol**: 8 aşamalı teknik hata tespiti, kanıt inceleme, `SuggestOnly` düzeltme adayları ve yayın kapısı doğrulaması.
- **Yayın Merkezi**: `ruhmanga.net` profilleri, PNG/Türkçe filigran, bölüm sonu görseli, webtoon dilimleme, WebP/PNG/JPEG optimizasyonu ve doğrulamalı ZIP paketi.
- **Ayarlar → Depolama Yönetimi**: Kategori bazlı disk kullanımı, düşük disk uyarısı ve yalnızca yeniden üretilebilir önbelleklerin güvenli temizliği.
- **Sorun Giderme**: Canlı sistem denetimi, Hakkında sürüm bilgileri ve gizli anahtarları temizlenmiş JSON tanılama raporu.

## 4. Kullanıcı Verileri, Güncelleme ve Kaldırma
- Standart kurulum verileri `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\` altında tutulur.
- Güncelleme sırasında ayarlar, SQLite veritabanı, seriler ve modeller korunur.
- Kaldırma işlemi yalnızca kurulu program dosyalarını siler; modelleriniz ve projeleriniz korunur.
