[![CI](https://github.com/Jixoid/QW/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/QW/actions/workflows/ci.yml)
[![Sürüm](https://img.shields.io/github/v/release/Jixoid/QW)](https://github.com/Jixoid/QW/releases/latest)
[![Lisans](https://img.shields.io/github/license/Jixoid/QW)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW, Rust ile geliştirilmiş minimalist, modern bir sistem programlama dili ve modüler derleyici altyapısıdır. Yerel makine kodu için LLVM, GPU shader'ları için SPIR-V ve HLSL SM 6.6, donanım için CIRCT/MLIR arka uçlarını destekleyen, arena bellek yönetimli temiz bir mimariye odaklanmaktadır.

Diğer diller: [en](README.md)

Dökümantasyon: [indeks](docs/README.md)

---

## Öne Çıkan Özellikler

- **Minimalist ve Açık Sözdizimi:** Önek işaretçiler (`^T`), güvenli referanslar (`&T`), opsiyonel (`?T`) ve sonuç (`<T ! E>`) tipleri içeren temiz PEG tabanlı sözdizimi.
- **İfade Odaklı Model:** Blok sonu ifadeleri, örüntü eşleme (`match`) ve ifade tabanlı kontrol akışı (`if/else`, `loop/else`, `while/else`, `for/in/else`).
- **Sahiplik ve Ödünç Alma:** Taşıma, kapsam sonunda bırakma (drop) ve ödünç denetleyicisinin sınadığı referanslar; çöp toplayıcı yoktur.
- **Trait'ler ve Generic'ler:** Generic kod her tip için özelleştirilir; tipin ancak çalışırken bilindiği yerde `&dyn Trait` metot tablosu üzerinden çağırır.
- **SIMD ve Ölçeklenebilir Vektörler:** Sabit boyutlu SIMD vektörleri (`[T * N]`) ve mimariden bağımsız ölçeklenebilir vektörler (`[T *]`) için birinci sınıf dil desteği.
- **Yüksek Performanslı Çok Aşamalı Derleyici:** Bitişik bellek arenaları, hafif 32-bit düğüm kimlikleri (ID) ve merkezi string dize havuzu (interner) üzerine inşa edilmiştir.
- **Entegre Araçlar ve Çoklu Arka Uç:** Yerel nesne dosyası üretimi ve `ld.lld` bağlama, SPIR-V, HLSL SM 6.6 ve CIRCT kod üretimi, hızlı kontrol (`check`), testler (`test`), biçimlendirme (`fmt`), LSP (`lsp`), aşama profillemesi (`--timings`, `--usages`) ve yerel çalıştırma (`qw run`) desteğine sahip `qw` komut satırı arayüzü.

---

## Derleyici Mimarisi

Derleme hattı beş aşamadan oluşur:

```
Kaynak (.qw) ──> Aşama 1: Ayrıştırma ve Kapsam ──> Aşama 2: HIR ve Tipler ──> Aşama 3: MIR ve Ödünçler ──> Aşama 4: LIR ve Yerleşim ──> Aşama 5: Arka Uçlar (LLVM / SPIR-V / HLSL / CIRCT)
```

1. **Aşama 1 (Önyüz):** Bayt seviyesinde hızlı sözcüksel analiz (`qwc_lexer`), Pratt sözdizim analizi (`qwc_parse`), AST arenası (`qwc_ast`) ve sözcüksel kapsam/içe aktarma çözümlemesi (`qwc_resolve`).
2. **Aşama 2 (Anlamsal Analiz):** Üst seviye ara temsil üretimi (`qwc_hir_gen`), tip denetimi ve katı imza kontrolü, yerleşik çekirdek tipler (`qwc_intrinsic`), sembol dışa aktarım haritası (`ExportMap`) ve QW Birim serileştirmesi (`.qwu`).
3. **Aşama 3 (Taşımalar ve Ödünçler):** Fonksiyon gövdelerinin yerler üzerinde temel bloklara dökülmesi (`qwc_mir`), taşıma ve ödünç denetimi ile drop'ların yerleştirilmesi (`qwc_borrow`).
4. **Aşama 4 (Alt Seviye IR ve Yerleşim):** SSA kontrol akış çizgesi (`qwc_lir`), bellek boyutu ve hizalama hesaplamaları, VMT tabloları üretimi ve Fat Pointer çözümlemesi.
5. **Aşama 5 (Arka Uçlar ve Yürütme):** Inkwell ile yerel LLVM nesne çıktısı (`qwc_cgen_llvm`, `build/<variant>/out.o`), `ld.lld` ile bağlama ve yerel yürütme, ayrıca SPIR-V (`qwc_cgen_spirv`), HLSL SM 6.6 (`qwc_cgen_hlsl`) ve CIRCT (`qwc_cgen_circt`) arka uçları.

Ayrıntılı bilgi için [Derleyici Mimarisi](docs/internals/architecture.md) belgesine göz atabilirsiniz.

---

## Hızlı Başlangıç

### Derleyiciyi Derleyin

```bash
cargo build --release
```

### Bir QW Projesi Başlatın ve Çalıştırın

```bash
# Yeni bir paket oluşturun
cargo run -- init --path my_project
cd my_project

# Derleyip yerel olarak çalıştırın
cargo run -- run

# Yerel derleme çıktısı üretin
cargo run -- build
```

---

## Dökümantasyon

Tüm teknik belgelere [`/docs`](docs/README.md) dizininden erişebilirsiniz ([Dökümantasyon Dizini](docs/README.md)):

### Dil Dokümantasyonu (`docs/lang/`)
- [**Dil Dokümantasyonu Dizini (`docs/lang/README.md`)**](docs/lang/README.md) - QW ile kod yazanlar için giriş noktası.
- [**Sözdizimi ve Dilbilgisi (`docs/lang/syntax.md`)**](docs/lang/syntax.md) - Resmi PEG dilbilgisi kuralları, anahtar kelimeler, operatörler ve ifadeler.
- [**Tip Sistemi Tanımı (`docs/lang/type-system.md`)**](docs/lang/type-system.md) - İlkel tipler, yapılar, trait'ler, generic'ler, variant'lar, işaretçiler ve vektörler.
- [**Çekirdek Kütüphane ve Yerleşikler (`docs/lang/core-and-libs.md`)**](docs/lang/core-and-libs.md) - `core::*` API'leri, ilkel metotlar, `size_of`/`align_of`, GPU yardımcıları ve `libs/`.
- [**CLI ve Yapılandırma (`docs/lang/cli-and-config.md`)**](docs/lang/cli-and-config.md) - `qw` komut satırı kullanımı, derleyici bayrakları ve `qw.conf` formatı.

### Derleyici İç Yapısı (`docs/internals/`)
- [**İç Yapı Dizini (`docs/internals/README.md`)**](docs/internals/README.md) - Derleyici ve araç zinciri geliştiricileri için giriş noktası.
- [**Derleyici Mimarisi (`docs/internals/architecture.md`)**](docs/internals/architecture.md) - Derleme aşamaları, crate haritası ve bellek modeli.
- [**Lang Item'lar ve Intrinsic'ler (`docs/internals/lang-items.md`)**](docs/internals/lang-items.md) - `CoreKrate`, `![lang]` bağlamaları ve arka uç kod üretimi.
- [**VMT ve Fat Pointer ABI (`docs/internals/abi-vmt.md`)**](docs/internals/abi-vmt.md) - Metot tabloları ve dinamik çağrı.
- [**İsim Karıştırma (Name Mangling) (`docs/internals/mangling.md`)**](docs/internals/mangling.md) - Fonksiyonların, metotların ve örneklerin sembol adları.

---

## Lisans

Bu proje yalnızca GNU Genel Kamu Lisansı sürüm 3 (GPLv3) altında lisanslanmıştır.

Telif Hakkı Kadir Aydın.

> **Not:** `qw` için `rtl`, `sys` ve `std` kütüphaneleri, Mozilla Kamu Lisansı sürüm 2.0 (MPL-2.0) altında ayrı olarak lisanslanmıştır.

---

## QAOS

Açık kaynak topluluğu tarafından ❤️ ile geliştirildi.
