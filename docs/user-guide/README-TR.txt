RuhManga AI Studio v1.0.0-rc.1 — Hızlı Başlangıç (Türkçe)
=========================================================

1. KURULUM VEYA TAŞINABİLİR (PORTABLE) ÇALIŞTIRMA
- Standart Kurulum: `RuhManga-AI-Studio-v1.0.0-rc.1-windows-x64-setup.exe` dosyasını çalıştırın.
  Yönetici izni gerektirmez (kullanıcı bazlı kurulum). Masaüstü ve Başlat Menüsü kısayolu oluşturur.
- Taşınabilir (Portable) Sürüm: `RuhManga-AI-Studio-v1.0.0-rc.1-windows-x64-portable.zip` arşivini
  yazılabilir bir klasöre çıkarın ve `ruhmanga-desktop.exe` dosyasını çalıştırın.
  Yanındaki `portable.toml` dosyası sayesinde tüm ayarlar, veritabanı ve önbellekler bu klasördeki
  `data\` dizininde saklanır.

2. MEVCUT AI MODELLERİNİ YENİDEN KULLANMA (YENİDEN İNDİRMEDEN)
- Portable sürümde `portable.toml` içine mevcut model klasörünüzü yazabilirsiniz:
    models_dir = "C:\\path\\to\\models"
- Standart kurulumda mevcut modeller `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\models` veya
  uygulama ayarlarındaki model dizininden SHA-256 doğrulamasıyla doğrudan kullanılır.
- Eksik modelleri sol menüdeki `Model Merkezi` ekranından tek tıkla indirebilirsiniz.

3. İLK MANGA ÇEVİRİSİ
- Sol menüden `Çeviri Stüdyosu` ekranını açın, manga/webtoon sayfanızı sürükleyip bırakın,
  kaynak dili seçin ve çeviriyi başlatın.
- İnce ayar için `Görsel Editör`, çoklu bölüm için `Toplu İşlemler`, denetim için `Kalite Kontrol`,
  ruhmanga.net için WebP/filigran/ZIP hazırlamak için `Yayın Merkezi` ekranlarını kullanın.

4. ÇEVRİMDIŞI ÇALIŞMA VE GÜVENLİK
- Gerekli modeller indirildikten sonra uygulama %100 çevrimdışı çalışır.
- Orijinal manga dosyalarınız hiçbir zaman değiştirilmez.
- Bu sürüm imzasız (unsigned) release candidate paketidir; kurulumda Windows SmartScreen uyarısı
  görülebilir. Dosya bütünlüğünü `SHA256SUMS.txt` ile doğrulayabilirsiniz.

5. KALDIRMA VE YEDEKLEME
- Uygulamayı Windows "Yüklü Uygulamalar" bölümünden kaldırdığınızda yalnızca program dosyaları
  silinir; AI modelleriniz, SQLite seri veritabanınız, çevirileriniz ve ayarlarınız korunur.
