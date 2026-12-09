[![CI](https://github.com/Jixoid/Mochi/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/Mochi/actions/workflows/ci.yml)
[![Lisans](https://img.shields.io/github/license/Jixoid/Mochi)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW, Rust ile geliştirilmiş minimalist, modern bir sistem programlama dili ve modüler derleyici altyapısıdır. Yerel makine kodu için LLVM, GPU shader'ları için SPIR-V ve donanım için CIRCT/MLIR arka uçlarını destekleyen, arena bellek yönetimli temiz bir mimariye odaklanmaktadır.

Diğer diller: [en](README.md) | [Dökümantasyon Dizini](doc/README.md)

---

## Öne Çıkan Özellikler

- **Minimalist ve Açık Sözdizimi:** Önek işaretçiler (`^T`), güvenli referanslar (`&T`), opsiyonel (`?T`) ve hata (`!T`) tipleri içeren temiz PEG tabanlı sözdizimi.
- **İfade Odaklı Model:** Blok sonu ifadeleri, örüntü eşleme (`match`) ve ifade tabanlı kontrol akışı (`if/ef/else`, `loop/else`, `while/else`, `for/in/else`).
- **Polimorfizm ve Fat Pointer'lar:** Tekil veri kalıtımlı değer yapıları (struct), negatif ofsetli Sanal Metot Tabloları (VMT) üzerinden sıfır maliyetli yukarı çevrim (upcasting) ve dinamik arayüz (iface) çağrıları.
- **SIMD ve Ölçeklenebilir Vektörler:** Sabit boyutlu SIMD vektörleri (`[T * N]`) ve mimariden bağımsız ölçeklenebilir vektörler (`[T *]`) için birinci sınıf dil desteği.
- **Yüksek Performanslı Çok Aşamalı Derleyici:** Bitişik bellek arenaları, hafif 32-bit düğüm kimlikleri (ID) ve merkezi string dize havuzu (interner) üzerine inşa edilmiştir.
- **Entegre Araçlar ve Çoklu Arka Uç:** Yerel nesne dosyası üretimi ve `ld.lld` bağlama, SPIR-V ve CIRCT kod üretimi, hızlı kontrol (`check`), LSP (`lsp`), aşama profillemesi (`--timings`, `--usages`) ve yerel çalıştırma (`qw run`) desteğine sahip `qw` komut satırı arayüzü.

---

## Derleyici Mimarisi

Derleme hattı dört bağımsız ve ayrık aşamadan oluşur:

```
Kaynak (.qw) ──> Aşama 1: Ayrıştırma ve Kapsam ──> Aşama 2: HIR ve Tipler ──> Aşama 3: MIR ve Bellek ──> Aşama 4: Arka Uçlar (LLVM / SPIR-V / CIRCT)
```

1. **Aşama 1 (Önyüz):** Bayt seviyesinde hızlı sözcüksel analiz (`qwc_lexer`), Pratt sözdizim analizi (`qwc_parse`), AST arenası (`qwc_ast`) ve sözcüksel kapsam/içe aktarma çözümlemesi (`qwc_resolve`).
2. **Aşama 2 (Anlamsal Analiz):** Üst seviye ara temsil üretimi (`qwc_hir_gen`), tip denetimi ve katı imza kontrolü, yerleşik çekirdek tipler (`qwc_intrinsic`), sembol dışa aktarım haritası (`ExportMap`) ve QW Birim serileştirmesi (`.qwu`).
3. **Aşama 3 (Orta Seviye IR ve Yerleşim):** Kontrol Akış Çizgesi (CFG) inşası (`qwc_mir`), bellek boyutu ve hizalama hesaplamaları, VMT tabloları üretimi ve Fat Pointer çözümlemesi.
4. **Aşama 4 (Arka Uçlar ve Yürütme):** Inkwell ile yerel LLVM nesne çıktısı (`qwc_cgen_llvm`, `build/<variant>/out.o`), `ld.lld` ile bağlama ve yerel yürütme, ayrıca SPIR-V (`qwc_cgen_spirv`) ve CIRCT (`qwc_cgen_circt`) arka uçları.

Ayrıntılı bilgi için [Derleyici Mimarisi (Architecture.md)](doc/Architecture.md) belgesine göz atabilirsiniz.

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

Tüm teknik belgelere [`/doc`](doc/README.md) dizininden erişebilirsiniz:

- [**Dökümantasyon Dizini (`doc/README.md`)**](doc/README.md) - Belgelerin genel özeti ve rehber.
- [**Sözdizimi ve Dilbilgisi (`doc/Syntax.md`)**](doc/Syntax.md) - Resmi PEG dilbilgisi kuralları, anahtar kelimeler, operatörler ve ifadeler.
- [**Derleyici Mimarisi (`doc/Architecture.md`)**](doc/Architecture.md) - Derleme aşamaları, crate haritası ve bellek modeli.
- [**Tip Sistemi Tanımı (`doc/TypeSystem.md`)**](doc/TypeSystem.md) - İlkel tipler, yapılar, arayüzler, trait'ler, variant'lar, işaretçiler ve vektörler.
- [**VMT ve Fat Pointer ABI (`doc/VMT.md`)**](doc/VMT.md) - Sanal Metot Tabloları, negatif ofset başlıkları ve dinamik arayüz yönetimi.
- [**İsim Karıştırma (Name Mangling) (`doc/Mangling.md`)**](doc/Mangling.md) - Bağlayıcı uyumluluğu, mevcut derleyici implementasyonu ve EBNF ABI belirtimi.
- [**CLI ve Yapılandırma (`doc/CLI_and_Config.md`)**](doc/CLI_and_Config.md) - `qw` komut satırı kullanımı, derleyici bayrakları ve `qw.conf` formatı.

---

## Lisans

Bu proje yalnızca GNU Genel Kamu Lisansı sürüm 3 (GPLv3) altında lisanslanmıştır.

Telif Hakkı Kadir Aydın.

> **Not:** `qw` için `rtl`, `sys` ve `std` kütüphaneleri, Mozilla Kamu Lisansı sürüm 2.0 (MPL-2.0) altında ayrı olarak lisanslanmıştır.

---

## QAOS

Açık kaynak topluluğu tarafından ❤️ ile geliştirildi.
