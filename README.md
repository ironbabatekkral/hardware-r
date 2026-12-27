<img src="assets/logo.svg" width="72" alt="hardware-r logosu">

# hardware-r

Windows için anlık donanım izleyici. Rust ve [GPUI](https://gpui.rs) ile yazıldı. Servis veya
çekirdek sürücüsü istemez. Yönetici izni yalnız fan hızı için, istenirse kullanılır.

## Ne gösterir

- **CPU:** toplam ve çekirdek başına yük, saat hızı, sıcaklık, işlem ve iş parçacığı sayısı
- **Bellek:** fiziksel ve sanal bellek
- **Ekran kartları:** yük, sıcaklık, saat hızı, bellek. NVIDIA kartlarda istenirse güç
- **Diskler:** etkinlik, okuma ve yazma hızı, boş alan, sıcaklık
- **Ağ ve pil**
- **Uygulamalar:** işlemci, bellek ve GPU kullanımına göre sıralanabilir

Sol alttaki çark `Ayarlar` ekranını açar. En üstteki büyük gösterge CPU, bellek, GPU, iGPU, disk veya
ağ olabilir. Satırlar ve uygulama listesi tek tek gizlenebilir.

Bir değer sınırı aşınca turuncuya döner: işlemci 90 °C, ekran kartı 83 °C, disk 70 °C, bellek %90,
diskte %5'ten az boş alan, pilde %15.

## Nasıl çalışır

Tek exe iki süreç olarak çalışır. Tepsi süreci yalnızca Win32 kullanır, iki saniyede bir ölçer ve
simgede iki çubuk çizer: solda işlemci, sağda bellek. Simgeye tıklayınca GPUI penceresi ayrı bir
süreç olarak açılır, kapatınca tamamen sonlanır.

Ryzen 7 6800H ve 144 Hz ekranda ölçülen değerler:

| Süreç | İşlemci (tek çekirdeğin yüzdesi) | Ayrılan bellek | Görev Yöneticisi |
| --- | ---: | ---: | ---: |
| Tepsi | %0 | 2,5 MB | 2 MB |
| Pencere, boşta | yaklaşık %2 | 34 MB | 27 MB |

Pencere işlemciyle çizilir. Ekran kartı sürücüsü yüklenmediği için bellek düşük kalır.
NVIDIA güç ölçümü sürücünün kendi kütüphanesini yükler ve yaklaşık 20 MB ekler, bu yüzden kapalı gelir.

İlk çalıştırmada Windows ile başlama açılır. `Ayarlar` ekranından veya tepsi menüsünden kapatılabilir.

## Derleme

Visual Studio C++ araçları ve Windows SDK gerekir. Rust sürümünü `rust-toolchain.toml` seçer.

```powershell
cargo build --release
```

Çıktı: `target\release\hardware-r.exe`. Başlangıç kaydı exe'nin bulunduğu yolu kullanır, bu yüzden
ilk çalıştırmadan önce dosyayı kalıcı bir klasöre koy.

## Bilinen sınırlar

- İşlemci sıcaklığı tümleşik GPU'nun sensöründen okunur, çünkü ikisi aynı yongadadır. Tümleşik GPU
  yoksa gösterilmez.
- Fan hızı yalnız HP Omen ve Victus dizüstülerde okunur ve yönetici izni ister. `Yönetici izni iste`
  ayarı açıkken pencere UAC onayıyla açılır. Tepsi her zaman izinsiz çalışır.
- Pildeyken boşta olan NVIDIA kartın sıcaklığı okunmaz. Okumak kartı uyanık tutar.
- `vendor/` altında iki GPUI paketinin yamalı kopyası var, nedenleri
  [vendor/README.md](vendor/README.md) içinde.
