[![CI](https://github.com/Jixoid/QW/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/QW/actions/workflows/ci.yml)
[![Sürüm](https://img.shields.io/github/v/release/Jixoid/QW)](https://github.com/Jixoid/QW/releases/latest)
[![Lisans](https://img.shields.io/github/license/Jixoid/QW)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW, Rust ile geliştirilmiş minimalist, modern bir sistem programlama dili ve modüler derleyici araç zinciridir. Bitişik bellek arenaları kullanan temiz ve çok aşamalı bir mimariye sahiptir; yerel makine kodu için LLVM, GPU shader'ları için SPIR-V (Vulkan) ve HLSL SM 6.6 / DXIL (DirectX), donanım için CIRCT/MLIR arka uçlarını destekler.

Diğer diller: [en](README.md)

Dökümantasyon: [indeks](docs/README.md)

---

## Öne Çıkan Özellikler

- **Minimalist ve Açık Sözdizimi:** Önek işaretçiler (`^T`, `^mut T`), güvenli referanslar (`&T`, `&uniq T`), opsiyonel (`?T`), sonuç (`<T ! E>`), `if let` / `let .. else` / `else`, closure'lar, özellikler (`prop`), keyfi genişlikte tamsayılar (`i1`–`i128`, `u1`–`u128`) ve sabit bayt sıralı (endian) tamsayı tipleri.
- **İfade Odaklı Model:** Blok sonu ifadeleri, örüntü eşleme (`match`) ve ifade tabanlı kontrol akışı (`if`/`else if`/`else`, `loop`/`else`, `while`/`else`, `for`/`in`/`else`).
- **Sahiplik, Ödünç Alma ve Lineer Tipler:** Taşıma semantiği, ödünç denetleyicisi, kapsam sonunda deterministik `Drop` ve `![linear]` tipler; çöp toplayıcı yoktur.
- **Trait'ler, Generic'ler ve Dinamik Çağrı:** `reqs` kısıtlı ve her tip için özelleştirilen `generic<...>` blokları ve generic metotlar, varsayılan trait metotları, `![derive(...)]` ve VMT üzerinden `&dyn Trait` dinamik çağrısı.
- **SIMD ve GPU Shader'ları:** Sabit (`[T * N]`) ve ölçeklenebilir (`[T *]`) vektörler, GPU vektör/matris tipleri (`core::gpu`) ve SPIR-V (Vulkan) ile HLSL SM 6.6 / DXIL (DirectX) hedefleyen shader giriş noktaları.
- **Yüksek Performanslı Çok Aşamalı Derleyici:** Bitişik bellek arenaları, hafif 32-bit düğüm kimlikleri, merkezi string havuzu (interner), derleme zamanı hesaplama (`qwc_comptime`) ve artımlı `.qwu` birim derlemesi.
- **Entegre Araç Zinciri ve Kütüphaneler:** `qw` CLI (`init`, `build`, `run`, `check`, `test`, `clean`, `compile`, `explain`, `fmt`, `lsp`), eşlik eden `qw-compiler`, `qw-fmt` ve `qw-lsp` ikilileri, VS Code eklentisi (`lsp/`) ve dahili `core`, `sys`, `std`, `rtl` kütüphaneleri.

---

## Kısa Örnek

```qw
variant Shape {
  Circle(f32),
  Rectangle(f32, f32),
}

fun area(s: Shape) -> f32 {
  match s {
    Shape::Circle(r) => 3.14159 * r * r,
    Shape::Rectangle(w, h) => w * h,
  }
}

![entry]
pub fun main() -> i32 {
  let _ = area(Shape::Circle(2.0));
  ret 0;
}
```

---

## Derleyici Mimarisi

Araç zinciri birlikte çalışan dört ikili dosyadan oluşur: `qw` (`qwc_cli`, paket yöneticisi ve sürücü), `qw-compiler` (`qwc_compiler`), `qw-fmt` (`qwc_fmt`) ve `qw-lsp` (`qwc_lsp`). Her crate beş derleme aşamasından geçer:

```
Kaynak (.qw) ──> Aşama 1: Ayrıştırma ve Kapsam ──> Aşama 2: HIR ve Tipler ──> Aşama 3: MIR ve Ödünçler ──> Aşama 4: LIR ve Yerleşim ──> Aşama 5: Arka Uçlar (LLVM / SPIR-V / HLSL & DXIL / CIRCT)
```

1. **Aşama 1 (Önyüz):** Bayt seviyesinde hızlı sözcüksel analiz (`qwc_lexer`), Pratt sözdizim analizi (`qwc_parse`), AST arenası (`qwc_ast`), sözcüksel kapsam/içe aktarma çözümlemesi (`qwc_resolve`) ve `qwc_intrinsic::CoreKrate` ile `libs/core` derlemesi.
2. **Aşama 2 (Anlamsal Analiz):** HIR üretimi (`qwc_hir_gen` / `qwc_hir`), tip denetimi ve çıkarımı, monomorfizasyon, derleme zamanı değerlendirme (`qwc_comptime`), `ExportMap` üretimi ve artımlı `.qwu` birim serileştirmesi (`qwc_unit`, `qwc_serial`).
3. **Aşama 3 (Taşımalar ve Ödünçler):** Fonksiyon gövdelerinin yerler üzerinde temel bloklara dökülmesi (`qwc_mir_gen` / `qwc_mir`), taşıma/ödünç denetimi ve drop yerleştirme (`qwc_borrow`).
4. **Aşama 4 (Alt Seviye IR ve Yerleşim):** SSA kontrol akış çizgesi (`qwc_lir_gen` / `qwc_lir`), hedef bellek yerleşimi ve niche optimizasyonu (`qwc_target`), VMT üretimi, fat-pointer çözümlemesi ve optimize edici (`qwc_opt`).
5. **Aşama 5 (Arka Uçlar ve Bağlama):** Inkwell üzerinden yerel LLVM nesne çıktısı (`qwc_cgen_llvm`) ve `libs/rtl/<triple>/` ile `ld.lld` bağlaması, SPIR-V (`qwc_cgen_spirv`), HLSL SM 6.6 / DXC ile DXIL (`qwc_cgen_hlsl`) ve CIRCT/MLIR (`qwc_cgen_circt`).

Ayrıntılı bilgi için [Derleyici Mimarisi](docs/internals/architecture.md) belgesine göz atabilirsiniz.

---

## Hızlı Başlangıç

### Gereksinimler

- **Rust nightly** ([`rust-toolchain.toml`](rust-toolchain.toml) içinde sabitlenmiştir)
- **LLVM 22** (`LLVM_SYS_221_PREFIX` ortam değişkeni ayarlanmalıdır, örn. `/usr/lib/llvm-22`)
- **`ld.lld`** (yerel çalıştırılabilir dosyaları ve paylaşılan kütüphaneleri bağlamak için)

Önceden derlenmiş paketler [GitHub Releases](https://github.com/Jixoid/QW/releases/latest) sayfasında da mevcuttur. Paketleme tanımları [`packaging/arch/qw-bin/`](packaging/arch/qw-bin/PKGBUILD) (Arch Linux) ve [`packaging/windows/`](packaging/windows/qw.iss) (Windows) dizinlerindedir.

### Araç Zincirini Derleyin

```bash
cargo build --release -p qwc_cli -p qwc_compiler -p qwc_lsp -p qwc_fmt
```

`qw`, aynı dizindeki `qw-compiler`, `qw-fmt` ve `qw-lsp` yürütülebilir dosyalarını çağırır. `target/release` dizinini `PATH`'e ekleyerek `qw` komutunu doğrudan kullanabilirsiniz.

### Bir QW Projesi Oluşturun ve Çalıştırın

```bash
# Yeni bir paket oluşturun
qw init --path my_project

# Derleyip yerel olarak çalıştırın
qw run --path my_project

# Yerel derleme çıktısı üretin (SPIR-V / HLSL / DXIL / CIRCT için --target ekleyin)
qw build --path my_project

# Kod üretmeden hızlı tip ve ödünç kontrolü
qw check --path my_project

# Testleri çalıştırın, kodu biçimlendirin veya bir hata kodunu inceleyin
qw test --path my_project
qw fmt
qw explain E000c
```

`PATH` değiştirmeden (eşlik eden ikilileri derledikten sonra) sürücüyü `cargo run -p qwc_cli -- <komut> --path my_project` ile çalıştırabilirsiniz.

---

## Kütüphaneler ve Editör Desteği

- **`libs/core`:** `![lang]` ile bağlanan temel dil ilkelleri, operatör/karşılaştırma trait'leri, `Option`, slice'lar, yineleyiciler ve GPU yardımcıları.
- **`libs/sys`:** Alt seviye işletim sistemi syscall ve platform sarmalayıcıları.
- **`libs/std`:** Standart kütüphane (`io`, `fmt`, `alloc`, `vec`, `string`, `map`, `fs`, `env`, `process`, `math`, `rand`, `time`, `test`).
- **`libs/rtl`:** Yerel ikililere bağlanan hedefe özel çalışma zamanı başlangıç nesneleri.
- **`lsp/`:** Sözdizimi renklendirme ve `qw-lsp` entegrasyonu sunan VS Code eklentisi (`qw-vscode`).

---

## Dökümantasyon

Tüm teknik belgelere [`docs/`](docs/README.md) dizininden erişebilirsiniz:

### Dil Dokümantasyonu (`docs/lang/`)
- [**Dil Dokümantasyonu Dizini (`docs/lang/README.md`)**](docs/lang/README.md) - QW ile kod yazanlar için giriş noktası.
- [**Sözdizimi ve Dilbilgisi (`docs/lang/syntax.md`)**](docs/lang/syntax.md) - Resmi PEG dilbilgisi kuralları, anahtar kelimeler, operatörler ve ifadeler.
- [**Tip Sistemi (`docs/lang/type-system.md`)**](docs/lang/type-system.md) - İlkel tipler, yapılar, trait'ler, generic'ler, variant'lar, işaretçiler ve vektörler.
- [**Çekirdek Kütüphane ve Yerleşikler (`docs/lang/core-and-libs.md`)**](docs/lang/core-and-libs.md) - `core::*` API'leri, ilkel metotlar, `size_of`/`align_of`, GPU yardımcıları ve `libs/`.
- [**CLI ve Yapılandırma (`docs/lang/cli-and-config.md`)**](docs/lang/cli-and-config.md) - `qw` komutları, derleyici bayrakları ve `qw.conf` formatı.

### Derleyici İç Yapısı (`docs/internals/`)
- [**İç Yapı Dizini (`docs/internals/README.md`)**](docs/internals/README.md) - Derleyici ve araç zinciri geliştiricileri için giriş noktası.
- [**Derleyici Mimarisi (`docs/internals/architecture.md`)**](docs/internals/architecture.md) - Derleme aşamaları, crate haritası ve bellek modeli.
- [**Lang Item'lar ve Intrinsic'ler (`docs/internals/lang-items.md`)**](docs/internals/lang-items.md) - `CoreKrate`, `![lang]` bağlamaları ve arka uç kod üretimi.
- [**VMT ve Fat Pointer ABI (`docs/internals/abi-vmt.md`)**](docs/internals/abi-vmt.md) - Metot tabloları ve dinamik çağrı.
- [**İsim Karıştırma (`docs/internals/mangling.md`)**](docs/internals/mangling.md) - Fonksiyonların, metotların ve örneklerin sembol adları.

---

## Lisans

Derleyici ve araç zinciri yalnızca GNU Genel Kamu Lisansı sürüm 3 ([GPLv3](LICENSE)) altında lisanslanmıştır.

Telif Hakkı Kadir Aydın.

> **Not:** `libs/` altındaki `core`, `rtl`, `sys` ve `std` kütüphaneleri, Mozilla Kamu Lisansı sürüm 2.0 ([MPL-2.0](LICENSE-MPL-2.0)) altında ayrı olarak lisanslanmıştır.

---

## QAOS

Açık kaynak topluluğu tarafından ❤️ ile geliştirildi.
