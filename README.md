<p align="center">
  <img src="assets/logo.svg" width="88" alt="hardware-r logosu">
</p>

<h1 align="center">hardware-r</h1>

<p align="center">
  Windows için hafif, anlık donanım izleyici.<br>
  Tepside 2 MB, pencere açıkken 27 MB bellek kullanır.
</p>

<p align="center">
  <a href="https://github.com/ironbabatekkral/hardware-r/releases/latest"><b>Son sürümü indir</b></a>
</p>

<p align="center">
  <img src="assets/screenshots/main.png" width="400" alt="Ana ekran: üstte CPU yükü ve çekirdekler, altında bellek, ekran kartları, diskler, ağ ve pil">
  <img src="assets/screenshots/settings.png" width="400" alt="Ayarlar ekranı: büyük gösterge, listelenen satırlar ve tepsi seçenekleri">
</p>

> [!WARNING]
> Bu erken bir sürüm ve yalnız tek bir bilgisayarda (HP Victus, Ryzen 7 6800H, RTX 3050 Ti) denendi.
> Başka donanımda eksik ya da yanlış değerler görebilir, hatayla karşılaşabilirsin. Fan modunu
> kullanmak kendi sorumluluğundadır. Sorun yaşarsan
> [buradan bildir](https://github.com/ironbabatekkral/hardware-r/issues).

## Ne gösterir

| | |
| --- | --- |
| **CPU** | toplam ve çekirdek başına yük, saat hızı, sıcaklık |
| **Bellek** | fiziksel ve sanal bellek |
| **GPU ve iGPU** | yük, sıcaklık, saat hızı, bellek, istenirse NVIDIA güç tüketimi |
| **Diskler** | okuma ve yazma hızı, boş alan, sıcaklık |
| **Fanlar** | CPU ve GPU fan hızı (HP Omen ve Victus) |
| **Ağ ve pil** | indirme ve yükleme hızı, pil durumu |
| **Uygulamalar** | CPU, bellek ve GPU kullanımına göre sıralı liste |

En üstteki büyük göstergeyi sen seçersin; satırlar ve uygulama listesi tek tek gizlenebilir.

Bir değer sınırı aşınca turuncuya döner: CPU 90 °C, ekran kartı 83 °C, disk 70 °C, bellek %90,
diskte %5'ten az boş alan, pilde %15.

## Kurulum

1. [Son sürümden](https://github.com/ironbabatekkral/hardware-r/releases/latest) `hardware-r.exe`
   dosyasını indir.
2. Kalıcı bir klasöre koy. Windows ile başlama kaydı dosyanın bulunduğu yolu kullanır.
3. Çalıştır. Dosya imzasız olduğu için SmartScreen uyarı verebilir.

İlk çalıştırmada Windows ile başlama açılır; `Ayarlar` ekranından veya tepsi menüsünden kapatılabilir.
Kaldırmak için önce onu ve `Yönetici izni iste` ayarını kapat, tepsi menüsünden `Çıkış` de ve
dosyayı sil. `C:\Program Files\hardware-r` klasörü kaldıysa onu da sil.

## Kullanım

- **Tepsi simgesi:** soldaki çubuk CPU'yu, sağdaki belleği gösterir. Tıklayınca pencere açılır.
- **Çark:** sol altta, `Ayarlar` ekranını açar ve kapatır.
- **Esc:** ayarlardan çıkar, ana ekrandayken pencereyi kapatır.

## Fan modu

Yalnız HP Omen ve Victus dizüstülerde vardır. `Ayarlar > Yönetici izni iste` açılınca Windows bir
kez UAC onayı ister ve `Fan` satırı eklenir. Sonraki açılışlarda, program güncellenene kadar bir
daha sorulmaz. Bunun için programın bir kopyası `C:\Program Files\hardware-r` klasörüne konur ve
`hardware-r` adlı bir zamanlanmış görev eklenir. Ayarı kapatmak görevi siler. Tepsi her zaman
izinsiz çalışır.

- **Oto:** hızı HP'nin BIOS'u sıcaklığa göre ayarlar.
- **Maks:** iki fan da tam hızda döner. Pencere kapatılınca Oto'ya döner.
- **Isınınca Maks:** CPU, GPU veya iGPU 3 saniye boyunca seçilen sınırda kalırsa Maks'a geçer. Hepsi
  30 saniye boyunca sınırın en az 10 °C altında kalınca Oto'ya döner. Sınır 80, 85 ya da 90 °C olabilir,
  varsayılan 85 °C.

Koruma yalnız pencere açık ya da küçültülmüşken çalışır. Bu yüzden etkinken küçültülen pencere kapanmaz.

Victus 8A22 üzerinde okunan sınırlar:

| | CPU fanı | GPU fanı |
| --- | ---: | ---: |
| BIOS tablosundaki en düşük hız | 2300 rpm | 2200 rpm |
| BIOS tablosundaki en yüksek hız | 5800 rpm | 5500 rpm |
| Maks modunda ölçülen | 4900 rpm | 4700 rpm |

Program fana kendi seçtiği bir rpm göndermez. Maks, HP'nin kendi tam hız komutudur ve ölçülen hız tablodaki
üst sınırın altında kalır. Sürekli tam hız yine de daha çok ses ve yatak aşınması demektir; günlük kullanımda
Oto yeterlidir.

> [!CAUTION]
> Düşük mod ve elle hız bilerek yok. Bu modelde `0` hızı "otomatik" değil "dur" demektir ve denetimi
> HP'ye geri vermenin güvenli yolu doğrulanmadı.

OMEN Gaming Hub aynı BIOS ayarını kullanır, son komut geçerli olur. Orada fanı otomatikte bırakıp modu
tek programdan değiştir.

## Kaynak kullanımı

Ryzen 7 6800H ve 144 Hz ekranda ölçüldü:

| Süreç | CPU (tek çekirdeğin yüzdesi) | Ayrılan bellek | Görev Yöneticisi |
| --- | ---: | ---: | ---: |
| Tepsi | %0 | 2,5 MB | 2 MB |
| Pencere, boşta | yaklaşık %2 | 34 MB | 27 MB |

Tek exe iki süreç olarak çalışır. Tepsi süreci yalnızca Win32 kullanır. Pencere
[GPUI](https://gpui.rs) ile yazılmış ayrı bir süreçtir, kapatınca tamamen sonlanır. Ekran kartı sürücüsü
yüklenmesin diye pencereyi CPU çizer. NVIDIA güç ölçümü yaklaşık 20 MB eklediği için kapalı gelir.

## Bilinen sınırlar

- CPU sıcaklığı tümleşik GPU'nun sensöründen okunur, çünkü ikisi aynı yongadadır. Tümleşik GPU yoksa
  gösterilmez.
- Pildeyken boşta olan NVIDIA kartın sıcaklığı okunmaz. Okumak kartı uyanık tutar.
- CPU hızı Görev Yöneticisi'nden farklı çıkabilir. Burada temel hız değil, anlık hız gösterilir.
- Arayüz yalnız Türkçedir.

## Derleme

Visual Studio C++ araçları ve Windows SDK gerekir. Rust sürümünü `rust-toolchain.toml` seçer.

```powershell
cargo build --release
```

Çıktı: `target\release\hardware-r.exe`

## Lisans

[MIT](LICENSE). `vendor/` altındaki iki GPUI paketi Zed Industries'e aittir, Apache-2.0 ile lisanslıdır ve
değiştirilmiştir. Değişiklikler [vendor/README.md](vendor/README.md) içinde.
