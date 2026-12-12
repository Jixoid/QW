# QW Shader Desteği: Uygulama Planı

Bu belge QW'ye SPIR-V (Vulkan) shader desteğinin nasıl ve hangi sırayla ekleneceğini anlatır. Her adım ayrı bir commit olarak düşünüldü ve her adım `cargo self-test` ile geçmeden bir sonrakine geçilmez.

---

## 0. Kodun bugünkü durumu (Aralık 2026)

| Alan | Durum | Konum |
|---|---|---|
| MIR pointer tipi | `TypeKind::Ptr(u16)`; pointee bilgisi yok | `qwc_mir/src/types.rs:27` |
| MIR CFG | `Jump` / `Branch` / `Return` / `Unreachable`; döngü bilgisi yok | `qwc_mir/src/blocks.rs:22` |
| mir_gen döngüleri | `LoopFrame { continue_bb, exit_bb }` var ama MIR'a yazılmıyor | `qwc_mir_gen/src/builder.rs:44` |
| Shader stage | `ItemAttr::Shader{Vertex,Fragment,Compute}` bit bayrakları → `mir::Symbol.shader` | `qwc_hir/src/items.rs:79`, `qwc_mir/src/symbol.rs:42` |
| Attribute'lar | AST'de her düğüme `Vec<Attribute>` iliştirilebiliyor (`get_attached`) | `qwc_ast/src/attrs.rs`, `cfg.rs` |
| `[T * N]` | HIR'da `TypeKind::Vector`; mir_gen'de karşılığı yok | `qwc_hir/src/types.rs:67` |
| `core` | Rust ile üretiliyor; intrinsic'ler mir_gen'de isimle yakalanıyor | `qwc_intrinsic/src/lib.rs`, `qwc_mir_gen/src/expr_p/mod.rs:923-965` |
| SPIR-V backend | ~1200 satır, `rspirv` 0.13; selection merge'ü sezgisel olarak buluyor | `qwc_cgen_spirv/src/` |
| Hedef | `Triple::parse` `vulkan` ve `opencl`'ı tanımıyor | `qwc_target/src/lib.rs:262` |
| Test | e2e'de SPIR-V testi yok; `spirv-val` yerelde kurulu, CI'da kurulu değil | `qwc_cli/tests/e2e.rs` |

---

## 1. Temel tasarım kararları

Bu kararlar sonraki her adımı etkiliyor. Değiştirilecekse işe başlamadan değiştirilmeli.

**K1. MIR'da isteğe bağlı pointee.**
`TypeKind::Ptr(u16)` yerine `TypeKind::Ptr { space: u16, pointee: Option<TypeId> }`.
- LLVM backend `pointee`'yi yok sayar (opaque pointer olarak kalır).
- mir_gen pointee'yi yalnızca `SPECIFIED_ADDRESS_SPACES` diyalektinde doldurur. Diğer hedeflerde özyinelemeli tipler (`struct Node { next: &Node }`) serbest olduğu için pointee'yi düşürmek sonsuz özyinelemeye yol açardı; LLVM'in de buna ihtiyacı yok.
- Hâlâ düşürülmekte olan bir tipe geri dönen pointer opak kalır (`lowering_types` koruması). Bu yalnızca bir emniyet önlemi; asıl kural, HIR'da `DENY_RECURSIVE_TYPES` kontrolü (1.10).
- SPIR-V backend `pointee == None` gördüğünde açık bir hata verir (`u8*`'a düşmez). Şimdilik geçici olarak `u8*`'a düşüyor; 1.1'de hataya çevrilecek.

**K2. Storage class, address space'ten türetilir.** Tek bir tablo `qwc_target` içinde tutulur ve hem layout'ta hem backend'de kullanılır:

| space | SPIR-V | QW tarafında kaynağı |
|---|---|---|
| 0 | `Function` | yerel değişkenler |
| 1 | `Private` | modül düzeyindeki `static`'ler |
| 2 | `Uniform` | `![group, binding]` + salt okunur struct |
| 3 | `StorageBuffer` | `![group, binding]` + `&mut [T]` / `&[T]` |
| 4 | `PushConstant` | `![push_constant]` |
| 5 | `PhysicalStorageBuffer` | `BufPtr<T>` |
| 6 | `Input` | stage girişi |
| 7 | `Output` | stage çıkışı |
| 8 | `UniformConstant` | texture / sampler |
| 9 | `Workgroup` | `![workgroup]` static |

**K3. GPU diyalektinde fat pointer yok.**
`DialectOption::SPECIFIED_ADDRESS_SPACES` etkin olduğunda:
- `Slice(T)` bir `{ptr, len}` struct'ına düşürülmez. Tip `RuntimeArray(T)` olarak taşınır ve bir kaynak değişkenin (veya `BufPtr`'ın) hedefi olabilir.
- Uzunluk `OpArrayLength` ile okunur.
- Trait object ve VMT zaten `DENY_DYNAMIC_DISPATCH` ile yasak.

Bunun için MIR'a `TypeKind::RuntimeArray(TypeId)` eklenir.

**K4. Kontrol akışı kararları HIR'da verilir; MIR'da sadece asgari bir yapı bilgisi kalır.**
- Bugün mir_gen bir `LoopFrame` yığını tutuyor (`builder.rs:44`) ve `break` ile `continue`'nun hedefini bu yığından buluyor. Hedef bulunamazsa `expect` ile panikliyor (`route_p.rs:39`, `:57`). Bu geçici bir çözümdü ve kaldırılacak.
- HIR'da `break` ve `continue` hedef döngüyü açıkça taşıyacak: `Break { target: ExprId, val }` ve `Continue { target: ExprId }`. Burada `target`, ilgili `Loop` ifadesi. Döngü dışı kullanım, değer tipi ve döngü sonuç tipi kontrolleri zaten hir_gen'de yapılıyor; hedef de orada çözülecek.
- mir_gen hiçbir karar vermeyecek. Sadece `target`'tan bloklara (`continue_bb`, `exit_bb`, sonuç slotu) giden bir tablo kullanacak; yığın ya da kapsam mantığı olmayacak.
- MIR'a eklenen tek şey, SPIR-V'nin ihtiyaç duyduğu yapı ipucu: `Block`'ta isteğe bağlı bir `merge: Option<Merge>` alanı.
  - `Merge::Selection { merge_bb }`
  - `Merge::Loop { merge_bb, continue_bb }`
  - mir_gen bunu HIR yapısından doğrudan yazar. MIR'ı kullanan kod bu alanı yok sayabilir (LLVM yok sayıyor).
- Backend'deki `find_merge_block` sezgisi silinecek.
- GPU diyalektinde döngü içinden `return` desteklenecek: HIR, `return`'ü `ret_slot`'a yazıp `ret_flag`'i kuran ve `break` ile çıkan bir koda dönüştürecek; döngüden çıkışta `if ret_flag { return ret_slot }` kontrolü yapılacak.
- **Açık soru:** `loop`/`while`/`for` için `else` bloğunun anlamı belgelerde tanımlı değil. Bugün MIR'da `else_bb`'ye hiçbir yerden dallanılmıyor; yani `else` bloğu hiç çalışmıyor. Önerim Python'daki gibi: `else`, döngü `break` olmadan bittiğinde çalışsın. HIR bunu `loop { if c { body } else { break else_val } }` biçiminde açar ve MIR'daki `Loop` ifadesinin `elsb` alanı kalkar.

**K5. Kaynaklar yardımcı fonksiyonlara pointer ile geçer.**
- Texture, sampler ve buffer kaynakları yardımcı fonksiyonlara `UniformConstant` veya `StorageBuffer` pointer'ı olarak geçirilir. Vulkan logical addressing bunu "memory object declaration" pointer'ı olarak kabul ediyor.
- `spirv-val` bunu reddederse, kaynak alan fonksiyonlar için backend'de bir `always_inline` pass'ine geçilir. Bu yedek plan Faz 4'te değerlendirilir.

**K6. Stage I/O fonksiyon imzasından gelir.**
- Parametrelere ve dönüş struct'ının alanlarına attribute yazılır: `![loc = N]`, `![builtin: ...]`, `![flat]`, `![invariant]`, `![push_constant]`, `![group = G, binding = B]`.
- Entry point fonksiyonu MIR'da sıradan bir fonksiyon olarak kalır.
- SPIR-V backend parametresiz bir `void` wrapper üretir: wrapper global `Input`/`Output`/kaynak değişkenlerini okur, asıl fonksiyonu çağırır ve sonucu `Output` değişkenlerine yazar. Böylece DXIL ve Metal backend'leri aynı MIR'ı farklı şekilde sarabilir.

**K7. Layout struct'a özeldir.**
- `![layout: scalar | std430 | std140]` ve `![matrix: row_major]` HIR'dan MIR'a struct metadata olarak taşınır. MIR layout hesabı struct düzeyinde kural seçer.
- Varsayılan `scalar`'dır, `qw.conf` ile değiştirilebilir.
- Aynı struct hem açık layout gerektiren (buffer, push constant) hem gerektirmeyen (`Function`, `Input`) bir storage class'ta kullanılırsa, backend dekorasyonlu ve dekorasyonsuz iki ayrı `OpTypeStruct` üretir. glslang da böyle yapıyor.

**K8. `core` QW ile yazılmış bir kütüphanedir; `core::gpu` onun bir modülüdür.** *(Onaylandı; 2026-12-11'de netleştirildi.)*
- `core`'un tamamı `std/` ve `sys/` gibi QW kaynağına taşınır (Faz C). `qwc_intrinsic::new_core` ile Rust'ta HIR üretimi kalkar.
- Vektör, matris, `BufPtr<T>` ve texture tipleri ayrı bir `gpu` crate'inde değil, `core::gpu` modülünde tanımlanır.
- Derleyicinin tanıması gereken her öğe (tip, trait, gövdesiz fonksiyon) `![lang = "..."]` ile bağlanır (K9). Derleyici hiçbir öğeyi yolundan, adından ya da tip şeklinden tanımaz; yalnızca lang tablosuna bakar.

**K9. `![lang = "..."]` bağlama mekanizması.**
- Anahtar biçimi `tür::ad`:
  - `type::…` tipler: `type::i32`, `type::bool`, `type::str`, `type::Option`, `type::Ordering`, `type::vec3`, `type::mat4` …
  - `trait::…` trait'ler: `trait::Add`, `trait::AddAssign`, `trait::Neg`, `trait::Index`, `trait::IndexMut`, `trait::Deref`, `trait::PartialEq`, `trait::Eq`, `trait::PartialOrd`, `trait::Ord`, `trait::From`, `trait::TryFrom` …
  - `fn::…` gövdesiz fonksiyon ve metotlar: `fn::size_of`, `fn::align_of`, `fn::syscall3`, `fn::str::len`, `fn::int::add`, `fn::float::floor`, `fn::vec::dot`, `fn::mat::mul_vec` …
- Kurallar:
  - Bir anahtar tüm crate grafiğinde bir kez bağlanabilir.
  - `type::` anahtarları için derleyici öğenin biçimini doğrular (ör. `type::vec3`: aynı skaler tipte 3 alanlı struct; `type::i32`: gövdesiz `using`).
  - `trait::` anahtarları için trait'in metot ve ilişkili tip imzası doğrulanır.
  - `fn::` anahtarları gövdesiz olmalı; imza anahtarın beklediğiyle eşleşmeli.
  - Hepsi hir_gen'de denetlenir; yeni `CodedMsg` kodları ve `qwc_explain` girdileri.
- Lang tablosu `qwc_resolve`'da tutulur, `.qwu`'ya yazılır, bağımlı crate'ler okur. `PrimTypes` / `PrimOps` bu tablodan doldurulur.
- `fn::` çağrısı HIR'da genel bir `ExprKind::LangCall { key, args }` olur. mir_gen tek bir tablodan MIR ifadesine çevirir, karar vermez.
- K8'deki eski `![intrinsic = "..."]` önerisinin yerini alır.

---

## 2. Adımlar

### Faz 0 — Altyapı (MIR değişiklikleri, davranış değişikliği yok) — ✅ tamamlandı (2026-12-11)

Uygulama notları:
- 0.1: `TypeKind::Ptr { space, pointee }`; pointee yalnızca GPU diyalektinde dolu (K1). Bu sırada bir hata da düzeldi: `&:0 T` gibi address space ifadeleri HIR'da `u16` olarak tip kontrolünden geçmiyordu ve mir_gen'de ICE veriyordu. Artık HIR'da kontrol ediliyor.
- 0.2a: HIR'da `hir::LoopId`; `Loop { id, .. }`, `Break { target, val }`, `Continue { target }`. mir_gen'deki `LoopFrame` yığını kalktı; yerine `LoopId → LoopTargets` tablosu geldi.
- 0.2b: Döngüler artık `header → body → continue → header` biçiminde ve `break` `exit`'e gidiyor. Header `Merge::Loop` taşıyor; her `if` header'ı da `Merge::Selection` taşıyor. `--dump mir` bunları `loop_merge #a, continue #b` ve `merge #c` olarak gösteriyor.
- 0.5: `crates/qwc_cli/tests/shader_e2e.rs` (3 test) ve CI'da `spirv-tools`.
- Faz 1'e kalan ve `spirv-val`'da görülen hatalar: (1) fonksiyon parametreleri alloca'ya yazılıyor, bu da logical addressing'de "pointer'a pointer" değişkeni üretiyor; (2) `()` dönen fonksiyonlarda `OpReturnValue` yanlış tipte.


Bu fazın sonunda LLVM e2e testlerinin hepsi değişmeden geçmeli.

| # | İş | Dosyalar | Doğrulama |
|---|---|---|---|
| 0.1 | `Ptr { space, pointee }` (K1); bütün `Ptr(..)` kullanımlarını güncelle, mir_gen'de pointee'yi doldur | `qwc_mir/types.rs`, `qwc_mir_gen/{type_p,expr_p,builder}.rs`, `qwc_cgen_llvm`, `qwc_cgen_circt`, `qwc_mir/dump.rs` | `cargo self-test` |
| 0.2a | HIR'da `Break { target, val }` / `Continue { target }` (K4); hir_gen hedefi çözer; mir_gen'deki `LoopFrame` yığını yerine hedef→blok tablosu | `qwc_hir/exprs.rs`, `qwc_hir_gen/expr_p/{loop_p,route_p}.rs`, `specialize.rs`, `qwc_mir_gen/{builder,expr_p/route_p,expr_p/mod}.rs`, `qwc_unit` serileştirme | mevcut döngü e2e testleri + `self-test` |
| 0.2b | `Block.merge` (K4); `if`, `match` ve döngü üretiminde doldur, `--dump mir` çıktısında göster | `qwc_mir/blocks.rs`, `qwc_mir_gen/{blok_p,builder,expr_p}.rs` | dump çıktısı + `self-test` |
| 0.3 | `qwc_target` içinde address space ↔ storage class tablosu (K2) ve `Triple::parse` için `vulkan` / `opencl` desteği | `qwc_target/lib.rs` | birim test: `spirv64-unknown-vulkan` round-trip |
| 0.4 | `compile.rs` içinde SPIR-V için ptr layout'larını tablodan üret; PSB 8 bayt, diğerleri logical | `qwc_compiler/compile.rs` | — |
| 0.5 | e2e altyapısı: `compile_spirv(src) -> PathBuf` ve `assert_spirv_valid(path)` (`spirv-val --target-env vulkan1.3`). `spirv-val` bulunamazsa test atlanır ve bir uyarı basılır. CI'a `spirv-tools` paketi eklenir. | `qwc_cli/tests/shader_e2e.rs` (yeni), `.github/workflows/ci.yml` | boş bir compute shader `spirv-val`'dan geçer |

### Faz 1 — SPIR-V çekirdek doğruluğu — ✅ tamamlandı (2026-12-11)

Uygulama notları:
- Backend'in fonksiyon düşürme kısmı yeniden yazıldı. Her SSA değerinin SPIR-V tipi ve pointer bilgisi (`PtrInfo { pointee, sc }`) tutuluyor. `Gep`/`GepDyn` storage class'ı kaynaktan devralıyor. `GepDyn` yalnızca dizi indeksleme olarak destekleniyor; pointer aritmetiği hata veriyor.
- rspirv sabitleri tekilleştirmiyor; `TypeLow` artık sabitleri önbelleğe alıyor. Aksi halde aynı uzunlukta iki dizi farklı tip sayılıyordu.
- `()` değerleri hiç üretilmiyor: `()` dönüşü `void`, `()` parametreleri imzadan düşüyor, `()` alloca/store/load atlanıyor.
- Global değişkenler `Private` storage class'ta ve entry point interface listesinde.
- Ulaşılamayan bloklar yalnızca `OpUnreachable` içeriyor (merge/continue hedefi olarak var olmaları gerekiyor).
- Tamsayı cast'leri: eşit genişlikte `OpBitcast`; `OpUConvert` sonucu işaretsiz olmak zorunda olduğu için, işaretli hedefe genişletmede önce dönüştürme sonra bitcast yapılıyor.
- **1.8 gereksiz çıktı:** SPIR-V'de `OpReturn` her yapının içinde geçerli; döngü içinden `return`, dönüşüm olmadan `spirv-val`'dan geçiyor.
- **1.9 ertelendi:** Faz 1'de dış arayüz (stage I/O) yok; `bool` kontrolü Faz 3'te arayüzle birlikte yapılacak.
- **1.10:** Kontroller hir_gen'de, krate bittikten sonra çalışan `dialect_p.rs` içinde. `DENY_RECURSIVE_CALLS` çağrı grafiğinde döngü arıyor (E0035). `DENY_RECURSIVE_TYPES` (E0036) yazıldı ama şu an devreye giremiyor: dil özyinelemeli tipleri hiçbir hedefte desteklemiyor ("cyclic type definition" hatası daha önce çıkıyor).
- Ek HIR kontrolleri: GPU diyalektinde `var` ile referans tutulamaz (E0037), referansa referans alınamaz (E0038). mir_gen bu sayede pointer tipli `let` ve parametreleri alloca yerine SSA değeri olarak bağlıyor.
- `qwc_hir`'a genel bir çocuk-ifade gezicisi eklendi: `ExprKind::for_each_child`.
- Yol üstünde düzelen mir_gen hatası: döngü gövdesinin `()` değeri döngünün sonuç slotuna yazılıyordu.
- `match` ve `for` henüz HIR'da yok; testleri bu yüzden eklenmedi.
- Açık nokta: `spirv64` hedefinde `usize` 64 bit (`compile.rs`'de `nint: Some(64)` sabit). Bu yüzden indeksleme `Int64` capability'si istiyor. Vulkan için `usize`'ın 32 bit olması düşünülmeli.


| # | İş | Not |
|---|---|---|
| 1.1 | `type_p`: typed pointer `(pointee, sc)` önbelleği; pointee olmayan pointer'da hata | K1 |
| 1.2 | `inst_p`: her `Value` için `(pointee, sc)` bilgisini tutan bir harita; `Gep`/`GepDyn` sonucunun storage class'ı kaynağından devralınır | Bulgu #2 |
| 1.3 | `StackAlloca` komutlarını fonksiyonun ilk bloğunun başına topla (iki geçiş: önce topla, sonra üret) | Bulgu #3 |
| 1.4 | `FloatUnary`: `Neg` → `OpFNegate`; `Abs` / `Sqrt` → `GLSL.std.450` (`FAbs`, `Sqrt`) | Bulgu #4 |
| 1.5 | `Const::Array` / `Const::Struct` → `OpConstantComposite` | Bulgu #7 |
| 1.6 | `ModuleInfo` toplayıcı: capability ve extension'ları kullanıma göre ekle. Modül sürümü 1.6 olur. `Int64`, `Float64`, `Int16`, `Float16`, `Int8` yalnızca ilgili tip görülürse eklenir. | Bulgu #8 |
| 1.7 | `Block.merge` bilgisinden `OpSelectionMerge` / `OpLoopMerge` üret; `find_merge_block`'u sil (MIR tarafı 0.2b'de hazır) | K4, Bulgu #9 |
| 1.8 | GPU diyalektinde döngüden `return` dönüşümü (hir_gen) | K4 |
| 1.9 | `bool`'u dış arayüzde `u32`'ye düşür (şimdilik sadece hata; asıl dönüşüm Faz 3'te) | — |
| 1.10 | `DENY_RECURSIVE_TYPES` ve `DENY_RECURSIVE_CALLS` kontrollerini hir_gen'de uygula (bayraklar tanımlı ama hiçbir yerde kontrol edilmiyor) | K1 |
| 1.11 | GPU diyalektinde parametreleri alloca'ya kopyalama; `()` dönüşlerde `OpReturn` | Faz 0'da görülen `spirv-val` hataları |

**Testler** (`shader_e2e.rs`): `if/else`, `match`, `while`, `for`, `break`/`continue`, iç içe döngü, döngüden `return`, sabit dizi, struct, fonksiyon çağrısı, f32 matematiği. Her biri bir `![compute]` fonksiyonu içinde `spirv-val`'dan geçmeli.

### Faz G — Generic varsayılan tür parametreleri — ✅ tamamlandı (2026-12-11)

Uygulama notları:
- Sözdizimi `generic<T = f32>` ve `generic<A, B = A>`. `T: X` mevcut dilde bir *değer* parametresi (`N: usize`) anlamına geliyor; bu yüzden `generic<T: Num = f32>` biçimi yok. Sınırlar `reqs` ile yazılıyor.
- AST'de `ThingKind::DefaultType`, HIR'da `Thing::DefaultType` var. HIR ile birlikte `.qwu`'ya serileşiyor, bu yüzden G.5 ek iş gerektirmedi.
- Varsayılan, generic'in kendi kapsamında düşürülüyor. Kullanım yerinde, o ana kadar toplanan argümanlar yerine konarak hesaplanıyor (`Specialization::low_args`).
- Argümansız kullanım (`Pair`, `size()`) yalnızca *tüm* parametrelerin varsayılanı varsa açılıyor. Generic bloğunun içinde argümansız isimler bloğun kendi parametrelerini kullanmaya devam ediyor.
- Hata kodları:
  - E0039: varsayılansız parametre, varsayılanlı birinden sonra geliyor.
  - E003a: varsayılan sonraki bir parametreye ya da kendine atıf yapıyor.
  - E003b: değer parametresine varsayılan verilmiş.
  - E003c: argüman sayısı aralık dışında.
- `qw explain` girdisi eklenmedi; şu an yalnızca iki kodun girdisi var.
- Ertelenenler:
  - "Varsayılan, parametrenin sınırlarını sağlamalı" kontrolü yok, çünkü `reqs` sınırları dilde henüz hiç uygulanmıyor.
  - Generic argüman çıkarımı dilde olmadığı için "çıkarılamazsa varsayılan" kuralı da yok.
- Mevcut sorun (Faz G'den bağımsız): zorunlu parametresi olan bir generic, tip konumunda argümansız kullanıldığında (`size_of::<S>()`) hata vermiyor.


Shader'dan bağımsız bir dil özelliği. Faz 2'den önce bitmeli, çünkü `vec2<T = f32>` buna dayanıyor. Faz 0 ve Faz 1 ile paralel yürüyebilir.

**Sözdizimi:** `generic<T = f32> { ... }` ve sınırla birlikte `generic<T: Num = f32> { ... }`. Varsayılanı olan parametreler listenin sonunda olmalı.

| # | İş | Dosyalar |
|---|---|---|
| G.1 | Parser: generic parametre listesinde `= Type`; AST'de `GenericParam.default: Option<TypeId>` | `qwc_parse/src/item_p.rs` (`sub_generic`), `qwc_ast` |
| G.2 | Kontrol: varsayılanlı parametrelerden sonra varsayılansız parametre gelemez; varsayılan tür, parametrenin sınırlarını sağlamalı; varsayılan önceki parametrelere atıf yapabilir (`generic<T, U = T>`) | `qwc_hir_gen`, yeni `CodedMsg` kodları + `qwc_explain` |
| G.3 | Kullanım yerinde eksik argümanları varsayılanlarla doldur: tip konumunda (`vec2` → `vec2<f32>`) ve turbofish'te (`f::<>`). Çıkarım ile birlikte: argüman açıkça verilmemişse ve çıkarılamıyorsa varsayılan kullanılır. | `qwc_hir_gen/type_p`, `qwc_hir_gen/specialize.rs` |
| G.4 | Kimlik: `vec2` ile `vec2<f32>` aynı `DefPath::Spec`'i üretir (argümanlar her zaman tam listeye genişletilir) | `specialize.rs` |
| G.5 | `.qwu` serileştirmesine varsayılanları ekle, ki bağımlı crate'ler de kullanabilsin | `qwc_unit`, `qwc_resolve::ExportMap` |
| G.6 | `doc/Syntax.md` ve `doc/TypeSystem.md` güncellemesi | `doc/` |

**Testler:** `check_ok` / `check_err` ile sözdizimi ve kurallar; `compile_and_run` ile varsayılanlı bir generic struct ve fonksiyon; bağımlı crate üzerinden kullanım; `vec2` ile `vec2<f32>`'nin aynı tip sayılması.

### Faz C — `core`'u QW kaynağına taşıma ve `![lang]` (K8, K9) — ✅ tamamlandı (2026-12-12)

Faz 2'den önce yapılır; davranış değişikliği yoktur. Mevcut testlerin tamamı değişmeden geçmelidir.

| # | İş | Not |
|---|---|---|
| C.1 ✅ | `![lang = "..."]`: AST→HIR'da öğeye bağlama, lang tablosu, `.qwu`, doğrulama ve hata kodları | K9. Notlar aşağıda |
| C.2 ✅ | Gövdesiz `using` (`![lang = "type::i32"] pub using i32;`): yalnızca lang ile bağlıysa geçerli; tanımı derleyici verir. Gövdesiz `fun` için aynı kural | Parser + hir_gen |
| C.3 ✅ | `core/` QW kütüphanesi (`qw.conf`, `src/lib.qw`, `types`; `ops`, `cmp`, `convert`, `mem`, `sys` sonraki adımlarda). Derleyici `core`'u her crate'ten önce derler; her crate örtük olarak ona bağımlıdır. Release paketine eklenir | `qwc_intrinsic::CoreKrate`, `qwc_deps::DefaultDep` |
| C.4 ✅ | İlkel tipler ve `Ordering` `type::…` ile. `Option` ve `Result` taşınmaz (karar 2026-12-11): `?T` / `!T` yerleşik tipler olarak kalır | Bugünkü `TypeKind` temsilleri korunur, yalnızca bildirim yeri değişir |
| C.5 ✅ | Trait'ler QW'de yazılır ve `trait::…` ile bağlanır. hir_gen operatör ve dönüşüm dağıtımını `PrimOps` yerine lang tablosundan yapar | — |
| C.6 ✅ | İlkel operatörler: `impl i32: Add<i32> { ![lang = "fn::int::add"] fun add(self, rhs: i32) -> i32; }` gibi. hir_gen'deki tipe bakan doğrudan aritmetik yolu (`low_binary_arithmetic`'in Int/Float kolları) kalkar; `+` her zaman trait üzerinden çözülür, lang metodu `LangCall` → `IntArithmetic` olur | Risk: `{integer}` / `{float}` literal çıkarımı trait çözümüyle çalışmalı |
| C.6 kararları | (2026-12-11) C.6, Faz A'yı (adres uzayı genelleştirmesi) bekler. 1) `fn::` işlem anahtarları (`fn::int::add` …) birden çok metoda bağlanabilir; derleyicinin aradığı anahtarlar (`type::`, `trait::`, `fn::size_of` …) tek kalır. 2) İlkel tiplerin impl'leri `core`'da elle yazılır. 3) Literal işlenenlerde işlem tip değişkeniyle kurulur, literal çıkarımından sonra somut tipin trait'i uyguladığı denetlenir. 4) Bit işlemleri için `BitAnd`/`BitOr`/`BitXor`/`Shl`/`Shr` trait'leri eklenir; `char`, `bool`, işaretçi, enum ve flags işlemleri de trait üzerinden çözülür (enum/flags `==` artık `PartialEq` impl'i ister) | — |
| C.7 ✅ | `size_of`, `align_of`, `syscall0..6`, `str_len` → `fn::…`. mir_gen'deki isimle yakalama (`expr_p/mod.rs`'deki `"syscall0" …` eşleşmesi) kalkar | — |
| C.8 ✅ | `BuiltinMethod` (`FatLen`, `FloatAbs`, `FloatSqrt`, `IntMin` …) kalkar; yerine `core`'da `fn::…` ile bağlı metotlar | — |
| C.9 ✅ | `std::math`'teki `impl f32 { floor … }` `core`'a taşınır (`fn::float::floor` …). Karar K10 | — |
| C.10 ✅ | `qwc_intrinsic::new_core` kaldırılır; crate yalnızca anahtar listesini (enum) tutar ya da `qwc_hir`'a katılır | — |
| C.11 ✅ | Belgeler: `Syntax.md` (lang, gövdesiz `using`), `TypeSystem.md`, `Architecture.md` | — |

Generic impl (2026-12-11, C.8'in ön koşulu):
- `generic<...>` bloğundaki `impl` generic: tipi bloğun parametreleri üzerinde bir desen (`impl Box`, `impl Box<T>`, `impl [T]`). Metot araması alıcı tipini desenle eşleyip argümanları çıkarıyor ve metodun örneğini kuruyor (`generic_impl.rs`, `GenericImpl::find`); trait impl'leri ve operatörler de aynı yoldan. Bağımlılıktaki generic impl'ler kullanan crate'te örnekleniyor.
- Döngü düzeltmesi: bir tip parametresini adlandırmak artık generic bloğun tamamını değil yalnızca başlığını indiriyor (`ns_p::generic_header`). Blok listesi tamamlanmadan önce sahiplik `cmap.generic_items` / `generic_types` ile biliniyor.
- Statik çağrı (2026-12-12): `Box::<i32>::new()` ayrıştırıcıda zaten vardı; HIR `Path`'in ilk parçası `Spec` olunca çözemiyordu. `low_path` artık ilk parçası tip olan yolları (`&[u8]`, `Box::<i32>`) aynı yoldan çözüyor; `lookup_static_method` generic impl metodunu örnekliyor (`GenericImpl::instance`/`find`).
- Kısıt: `T` üzerinde trait sınırları yok (bilinen, eski kısıt).

C.9–C.11 notları (2026-12-12):
- `core` artık gövdeli fonksiyon taşıyor. Derleyici bağlarken (LLVM) `core`'un MIR'ini ve nesnesini derlemenin kendi çıktı dizininde (`<outdir>/core/out.o`) üretiyor; her fonksiyon ayrı bölümde, bağlama `--gc-sections` ile (kullanılmayan f16/f128 gövdeleri compiler-rt istemesin diye). SPIR-V'de bu nesne yok; orada `core` gövdeleri kullanılamaz.
- `std::math`'teki `impl f32`/`impl f64` (`floor`, `ceil`, `sin`, `cos`, `to_radians`, `to_degrees`) `core/src/prim.qw`'nin `float` modülüne taşındı. K10'a uygun: libm gerekmiyor, native'de QW gövdeleri; SPIR-V'de `floor`/`ceil`/`sin`/`cos` gövdesiz ve `fn::float::*`'a bağlı (yeni HIR `FloatFn`, MIR `FloatUnaryOp::{Floor, Ceil, Sin, Cos}`, `GLSL.std.450`). GLSL'de `Sin`/`Cos` 64 bit desteklemediği için `f64`'te yalnızca `floor`/`ceil`. `std::math`'in serbest fonksiyonları ve sabitleri yerinde.
- `partial_cmp`/`cmp`: ilkel `PartialOrd` ve `Ord` impl'leri artık elle yazılı (tamsayılar, `char`, işaretçiler için `Ord` da var); `lt`…`ge` işlemlere bağlı, `partial_cmp`/`cmp` QW gövdeli. `fn::{int,float,char,ptr}::partial_cmp` anahtarları kalktı.
- Bu sırada çıkan genel düzeltmeler: impl'ler aramadan indirildiğinde kendi modülünün kapsamı ve yoluyla indiriliyor (`cmap.impl_containers`, `Ctx::scope_path`); generic içindeki tip generic'in kapsamında çözülüyor; `trait::` öğeleri önce indiriliyor (`ItemLow::traits_first`, impl toplama trait imzalarını erken istiyor); süper trait denetimi derive edilmiş impl'leri de görüyor; trait impl metotları `pub` yazılmasa da public.
- C.10: `new_core`/`Intrinsic` C.7'de kalkmıştı; anahtarlar `qwc_hir::lang`'da. `qwc_intrinsic`'te yalnızca `core`'u kaynaktan kuran `CoreKrate` var.
- Kısıtlar: dilde `T` → `?T` dönüşümü yok, bir değeri sarmanın tek yolu `if c { v }` (tamsayı `partial_cmp`'i `if true { self.cmp(other) }`). `?` ve `!!` HIR→MIR'de uygulanmamış (`todo!`), yani `?T` sonuçları henüz tüketilemiyor.

C.8 notları (2026-12-11):
- `BuiltinMethod`, `ExprKind::BoundBuiltinMethod` ve `infer_p`'deki ad eşleşmeleri (`"len"`, `"abs"` …) kalktı. Metotlar `core/src/prim.qw`'de: tamsayılarda `abs`/`min`/`max`/`clamp`, kayan noktalılarda ayrıca `sqrt`, `str`'de `len`/`ptr`/`as_bytes`, `[T]`'de (generic impl) `len`/`ptr`/`mut_ptr`. Anahtarlar `LangNs::Op`'ta (`fn::int::min`, `fn::str::len`, `fn::slice::len` …). `str`/`[T]` impl'leri CIRCT'te kapalı (`by_ref` modülü).
- Satır içi açma artık argüman denetiminden sonra (`low_call` sonunda): sayı ve tip hataları sıradan çağrı hatası. `ptr`/`mut_ptr` `unsafe` istiyor (E002a). Örneklerin anahtarı şablondan okunuyor (`LangOp::lang_key`).
- Literal alıcı (`(-5).abs()`, `3.min(x)`): metot varsayılan tipten (`i32`/`f64`) bulunuyor ama işlem çıkarım değişkeniyle üretiliyor; metodun son tipte var olduğu çıkarımdan sonra denetleniyor (`LangOp::literal_method`, `OpCheck { trait_ty: None }`).
- `&[T]::from_raw` da `core`'a taşındı (`impl &[T]` / `impl &mut [T]`, `fn::slice::from_raw`, SPIR-V'de kapalı); `BoundBuiltinStatic` ve `"from_raw"` ad eşleşmesi kalktı. Düzeltilenler (2026-12-12): string literal içeriği artık NUL içermiyor (`"abc".len()` 3); NUL yalnızca üretilen veride, C fonksiyonları için (`string_sid`, MIR dizi uzunluğu +1, LLVM `const_string(.., true)`). Ham işaretçiler `core`'da `![derive(PartialEq, Eq, PartialOrd)]` ile karşılaştırılabiliyor (`fn::ptr::*`, generic takma ad `using Ptr = ^T`; SPIR-V'de kapalı); derive generic bloktaki takma adlarda da çalışıyor (türetilmiş impl bloğun listesine giriyor). `Ctx::type_name` bağımlılıktaki generic parametrelerinde çöküyordu (`self.cre.get` → `self.get`).

C.7 notları (2026-12-11):
- `size_of`/`align_of` (gövdesiz generic) ve `syscall0..6` (CIRCT'te `cfg` ile kapalı) `core/src/lib.qw`'de `![lang = "fn::…"]` ile bildiriliyor. hir_gen çağrıyı anahtardan açıyor (`LangOp::builtin_fn`): `SizeOf(T)`/`AlignOf(T)`, ya da yeni HIR ifadesi `Syscall { args }`. Generic örneğin anahtarı şablonundan okunuyor (`SpecOrigin::Item`).
- mir_gen'deki ad eşleşmesi (`"syscall0" …`) ve gövdeye bakarak `size_of` yakalama kalktı; MIR gövdesiz ve `![C]` olmayan fonksiyonları üretmiyor (çağrıları zaten satır içi).
- `qwc_intrinsic::Intrinsic` kaldırıldı; crate'te yalnızca `CoreKrate` kaldı (C.10'un bir kısmı).
- `str_len` diye bir öğe yoktu (yalnızca eski bir yorumda geçiyordu).
- Kısıt: `pub use` crate dışına aktarılmıyor (`ExportMap` `use`'u görmüyor), bu yüzden öğeler alt modül yerine doğrudan `lib.qw`'de.

C.1 notları (2026-12-11):
- Anahtarlar `hir::LangKey` enum'unda (`qwc_hir/src/lang.rs`); şimdilik Rust `core`'unun içerdiği tipler, trait'ler ve `size_of`/`align_of`/`syscall0..6`. Sonraki adımlar listeyi genişletir.
- Tablo `qwc_resolve` yerine `impl` tablosu gibi `hir::Krate` içinde tutuluyor; `.qwu` sürümü 2 oldu. Arama `Krate::lang_item` ve `Deps::lang_item` ile.
- Bağlama `ItemLow::low`'da (`item_p/lang_p.rs`, `LangBind`). Hatalar: E003d bilinmeyen anahtar, E003e zaten bağlı, E003f öğe türü uymuyor, E0040 değer string değil.
- Geçici Rust `core`'u kendi öğelerini aynı tabloya kaydediyor; birim testi her anahtarın tam bir kez bağlandığını denetliyor. C.3'te QW kaynağı bu kaydı devralacak.
- Ertelenenler: `impl` içindeki metotların bağlanması ve gövdesiz `fn::` kuralı (C.6), anahtar başına imza doğrulaması (anahtarı kullanan adımlarda), `qwc_explain` girdileri.

C.2 notları (2026-12-11):
- AST'de `ItemKind::Using(Option<TypeId>)`; tip yoksa hir_gen tipi `LangKey::builtin_type`'tan kurar (`bool`, `char`, `str`, tamsayılar, `isize`/`usize`, `f16`..`f128`).
- Hatalar: E0041 tipsiz `using` lang ile bağlı değil, E0042 anahtarın yerleşik tipi yok.
- Gövdesiz `fun` kuralı ertelendi: bugün `![C]` dış fonksiyonları gövdesiz yazılıyor; `fn::` gövdeleri C.6/C.7'de geldiğinde "gövdesiz fonksiyon ya `![C]` ya da `![lang]` olmalı" kuralı eklenecek.
- Gözlem: lang ile kurulan bir `i32`, Rust `core`'unun `i32`'sinden ayrı bir tip. C.3/C.4'te `type::i32` yalnızca QW `core`'unda bağlanacak ve `PrimTypes` lang tablosundan doldurulacak; böylece tek bir `i32` kalacak.
- CIRCT hedefinde `f16`..`f128` bugün tanımsız; QW `core`'unda bu, hedefe göre `cfg` ile çözülecek (C.3).

C.3 notları (2026-12-11):
- `core/` artık bir QW kütüphanesi; `core/src/types.qw` ilkel tipleri gövdesiz `using` ve `![lang = "type::…"]` ile bildiriyor (C.4'ün ilkel tip kısmı da böylece yapıldı). CIRCT'te `f16`..`f128` `![cfg(not(arch = "circt"))]` ile kapalı.
- Plandan sapma: `core`'u sürücü değil derleyici derliyor (`CoreKrate::build`), her derlemede kaynaktan ve süreç içinde. Nedenleri: `qw compile` ve e2e testleri sürücünün bağımlılık adımından geçmiyor; paralel testler aynı `core/build`'e yazarken yarışır; LSP ve `qw explain` aynı yolu kullanabiliyor. `core`'da nesne kodu gerektiren gövdeler geldiğinde (C.9) sürücünün `core`'u kütüphane olarak derlemesine geçilecek.
- `core`'un yeri `qwc_deps::DefaultDep::find("core")`: `QW_CORE`, `/usr/lib/qwc/core`, ardından derleyicinin yanındaki kaynak ağacı. `std`/`sys` de aynı yolu kullanıyor.
- Bootstrap kuralı: bağımlılıklarda ilkel tip tablosu yoksa hir_gen tabloyu derlenen crate'te kurar (`PrimTypes::create`); gövdesiz `using`'ler bu tiplere ad verir. Böylece tek bir `i32` var; bağımlı crate'te `type::i32`'yi yeniden bağlamak E003e.
- Geçiş: `qwc_intrinsic::Intrinsic::extend` `size_of`/`align_of`'u ve syscall'ları `core`'un HIR'ına ekliyor; bunlar C.7'de QW kaynağına taşınınca kalkacak (trait'ler C.5'te taşındı).
- Dosya okuyucu `qwc_parse::Parse::read_tree` oldu (derleyici ve `CoreKrate` ortak kullanıyor).

C.4 + C.5 notları (2026-12-11):
- `core/src/ops.qw` (`Add`..`Rem`, `AddAssign`..`RemAssign`, `Neg`, `Not`, `Deref`, `Index`, `IndexMut`), `core/src/cmp.qw` (`Ordering`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`), `core/src/convert.qw` (`From`, `TryFrom`). İmzalar Rust `core`'undakilerle aynı.
- Yol değişikliği: karşılaştırma trait'leri ve `Ordering` `core::ops` yerine `core::cmp` altında (plandaki modül düzeni).
- `PrimOps` ve `hir::LayoutInfo` kaldırıldı. hir_gen trait'i `Ctx::lang_trait` ile lang tablosundan buluyor; bağlı değilse E0043.
- `Option`/`Result` boyut kontrolü: trait içindeki `Self` ve ilişkili tipler (`<Self ! Error>`) boyutlarını impl'den alır, kontrol orada yapılır. Rust `core`'u bu kontrolden hiç geçmiyordu.
- `core` hedefin lehçesiyle derleniyor. Referans alan trait'ler (`*Assign`, `Index*`, `PartialEq`, `PartialOrd`, `Ord`) CIRCT'te (referans yok) ve SPIR-V'de (referans adres uzayı ister) `cfg` ile bildirilmiyor; `Deref` yalnızca CIRCT'te kapalı. Rust `core`'u bunları lehçe denetimine sokmadan tanımlıyordu, ama bu hedeflerde zaten uygulanamıyorlardı. GPU'da `Index`/`Deref` gerektiğinde (Faz 3/4, `BufPtr`) adres uzayı ile genel bir çözüm gerekecek.
- Operatör metot adları (`add`, `eq` …) hâlâ hir_gen'de sabit; trait başına tek metot olduğundan C.6'da trait'in kendisinden okunabilir.

C.6 notları (2026-12-11):
- İşlem anahtarları yeni `LangNs::Op` ad alanında: `fn::int::*`, `fn::float::*`, `fn::bool::*`, `fn::enum::eq/ne`, `fn::flags::*`; adlar trait metotlarıyla aynı (`bitand`, `add_assign` …). İşlem anahtarları birden çok metoda bağlanabilir; diğer anahtarlar tek kalır.
- `impl` içindeki metotlar artık `![lang]` ile bağlanabiliyor; lang'lı metot gövdesiz olabilir. Gövdesiz üst düzey fonksiyon ya `![C]` ya da `![lang]` olmalı (E0045).
- İlkel impl'ler `core/src/prim.qw`'de `![derive(...)]` ile (önce ~2350 satır elle yazılmış impl idi, derive ile ~130 satıra indi). Referans alan trait'lerin derive'ları CIRCT için `cfg`'li `by_ref` modülündeki takma adlarda, kayan noktalılar `float` modülünde. `char` kendi işlemlerine bağlı (`fn::char::*`). Yeni trait'ler `BitAnd`/`BitOr`/`BitXor`/`Shl`/`Shr` ve atamalı biçimleri `core/src/ops.qw`'de.
- hir_gen'de tipe bakan aritmetik/karşılaştırma/bit yolları kalktı: her operatör `low_trait_op` ile trait'in impl metodunu buluyor; metot bir işleme bağlıysa `LangOp::build` ifadeyi satır içi kuruyor (`IntArithmetic` …), değilse çağrı. Metodun doğrudan çağrısı (`a.add(b)`) da satır içi.
- Literal işlenenler (`1 + 2`, `let x = 0; x < 10`): işlem tip değişkeniyle kuruluyor, zonk'tan sonra `LangOp::check_literals` somut tipin trait'i uyguladığını denetliyor.
- enum ve flags operatörleri artık impl istiyor; bunları `![derive(PartialEq, BitOr, …)]` yazıyor; derive yerleşik işlemi olan her tipte çalışır (tamsayı, kayan nokta, `bool`, `char`, enum, flags) (karar 2026-12-11): her trait için metotları `fn::enum::<metot>` / `fn::flags::<metot>` işlemlerine bağlı gövdesiz bir impl kurulur, `Self`, trait parametreleri ve ilişkili tipler tipin kendisidir (`item_p/derive_p.rs`). Kod üreten (makro tabanlı) derive sonraya bırakıldı. Hatalar: E0046 liste değil, E0047 enum/flags değil, E0048 işlem yok. `sys`'teki flags'ler derive kullanıyor. Flags `!`'ı tanımsız bitleri temizlemeye devam ediyor (`fn::flags::not`); örtüşme `><` yerleşik.
- Ertelenenler: `partial_cmp` (ve ilkel `Ord`) C.9'da QW gövdeleriyle yazıldı. CIRCT'te referans alan trait'ler kapalı olduğundan karşılaştırma ve atamalı operatörler çalışmıyor (Faz A gibi CIRCT ayrıca ele alınacak). `bool` için atamalı bit operatörleri yok (önceden de yoktu).

**Testler:** mevcut e2e ve shader testlerinin tamamı; lang hataları için `check_err` (bilinmeyen anahtar, iki kez bağlama, biçim/imza uyuşmazlığı, lang'sız gövdesiz `using`); bağımlı crate'in `core` lang öğelerini `.qwu` üzerinden görmesi.

### Faz A — Adres uzayı genelleştirmesi (C.6'dan önce)

**Sorun.** C.6'da `+`, `==`, `+=` her zaman trait üzerinden çözülecek. `PartialEq`/`PartialOrd` (`&self`, `&Rhs`) ve `*Assign` (`&mut self`) referans alıyor; SPIR-V referansta adres uzayı ister (E002d). Bugün bu trait'ler SPIR-V'de `cfg` ile kapalı, bu yüzden C.6'dan sonra GPU'da `i < n` ya da `x += 1` çalışmazdı.

**Kural (karar 2026-12-11).** Adres uzayı isteyen lehçede yazılmamış adres uzayı, fonksiyonun gizli bir generic parametresidir. CPU için yazılmış kod GPU'da değişmeden derlenir; her çağrıda uzay çağıranın referansından belirlenir ve fonksiyon o uzay için özelleştirilir. Adres uzayı olmayan lehçede (CPU) hiçbir şey değişmez.

- `x.&` / `x.&mut` yerin uzayını alır: yerel değişken → `Function`, `r.^` → `r`'nin uzayı, alan/indeks → üst yerin uzayı.
- Dönüş tipindeki yazılmamış uzay `self`'in, `self` yoksa tek referans parametresinin uzayını alır (elision); belirlenemiyorsa E002d.
- Açık uzay zorunlu kalır (E002d): struct alanları, global/static bildirimler, fonksiyon tipleri (`fun(&T)` değer olarak), giriş noktaları ve `![C]` dış fonksiyonları.
- Trait metot imzalarında yazılmamış uzay serbesttir; özelleştirme impl metodunda olur. Gövdesiz lang işlem metotları (C.6) örnek üretmez.
- CIRCT şimdilik kapsam dışı (referans yok); ayrıca ele alınacak.
- Sınırlar: SPIR-V logical adreslemede fonksiyon referans döndüremez (`spirv-val` reddeder; HIR'da henüz denetlenmiyor). Açık bir `generic<...>` içindeki fonksiyonun gizli uzayları desteklenmiyor (dış örneklemede `Template` düşüyor).

| # | İş | Not |
|---|---|---|
| A.1 ✅ | GPU lehçesinde `x.&`'in uzayı yerden belirlenir | `HiddenSpace::of_place`; operatörlerin otomatik `&`'ı da aynı kuralla |
| A.2 ✅ | `ItemAttr::Template`: gizli generic şablonları mir_gen'de kod üretmez; örnekler bayrağı taşımaz | `qwc_hir`, `qwc_mir_gen/symb_p.rs` |
| A.3 ✅ | Fonksiyon/impl metodu imzasında yazılmamış uzaylar için gizli `GenericNS` (her delik bir `u16` parametresi), dönüş için elision | `qwc_hir_gen/src/hidden_space.rs`; elision `&self`, yoksa girdilerdeki tek referans |
| A.4 ✅ | Çağrı yerinde (düz çağrı, metot, operatör) gizli argümanları argüman tiplerinden çıkar ve `Specialization` ile örnekle | `HiddenSpace::instantiate` / `op_call`; uzay ifadeleri kanonik, tip interner'ı artık uzayı da anahtarlıyor |
| A.5 ✅ | Trait imzalarında serbest uzay; impl ↔ trait eşleşmesi | `HiddenSpace::same`: açık bırakılan uzay her uzayla eşleşir |
| A.6 ✅ | `core`'da referans alan trait'leri SPIR-V'de aç (`cfg`'den `spirv`'i çıkar) | `core/src/ops.qw`, `cmp.qw` |
| A.7 ✅ | Testler: `fun read(p: &i32)` farklı uzaylarla, ayrı örnekler, `spirv-val`; E002d'nin kaldığı yerler | `shader_e2e.rs` (6 yeni test) |
| A.8 ✅ | Belgeler | `TypeSystem.md` §4, `SysIntrinsic.md` |

### Faz N — İsimli argümanlar — ✅ tamamlandı (2026-12-12)

- Parametre listesinde `?ad: T` isimli parametredir; isimli parametreler konumsalların arkasında gelir (`E0049`). Çağrıda `f(1, 2, ad: v)`; isimli argümanlar konumsalların arkasında, kendi aralarında istenen sırada.
- Tipi `?T` olan isimli parametre yazılmazsa `None` geçer; yazılırsa değer `?T`'ye sarılır (HIR `OptionSome`, `OptionNone`). Tipi `?T` olmayan isimli parametre zorunludur.
- HIR `TypeKind::Fun`'da `named: u16` (sondaki isimli parametre sayısı) var, `.qwu`'ya yazılır. hir_gen argümanları metot seçiminden önce bildirime göre sıralar (`expr_p/named_p.rs`, `NamedArgs`).
- Kodlar: `E0049`–`E004e`. Testler: `e2e_named_arguments`, `e2e_named_argument_errors`, bağımlı crate üzerinden `e2e_generic_impl_cross_crate`.

### Faz P — Property (K11) — ✅ tamamlandı (2026-12-12)

Shader'dan bağımsız, genel bir dil özelliği. Erişim `x.:ad` ile yazılır, alan erişiminden (`x.ad`) ayrıdır.

```qw
impl Rect {
	pub prop width: i32 {
		get(&self) { self.w }
		set(&mut self, val: i32) { self.w = val; }
	}
	pub prop area: i32 => { self.w * self.h }   // yalnız getter, alıcı &self
}

trait Sized2 {
	prop size: i32 { get(&self); }
}

r.:width = 4;          // set
let a = r.:area;       // get
```

- `prop` anahtar sözcüktür; `get`/`set` yalnızca `prop` bloğunun içinde anlam taşır. `impl`, struct içi `impl` ve trait gövdelerinde kullanılabilir; generic impl'lerde de çalışır.
- Ayrıştırıcı her erişimciyi sıradan bir metoda açar; metot adı `get:ad` / `set:ad` (`qwc_ast::PropAccessor`). `:` tanımlayıcıda bulunamadığından bu adlar hiçbir metotla çakışmaz. Bu yüzden `.qwu`, trait doğrulaması, generic özelleştirme ve mangling için ek iş yok.
- hir_gen: `x.:ad` getter çağrısına, `x.:ad = v` setter çağrısına açılır (`expr_p/prop_p.rs`, `PropLow`). Çağrı metot çağrısıyla aynı yoldan geçer (`operator_p::call_with`): gizli adres uzayları, generic impl, satır içi işlem.
- Property bir yer (place) değildir: `x.:ad += v`, `x.:ad.&` hatası (`E0056`). Bileşik atama referans alınamadığı için şimdilik yok.
- Kodlar: `E004f` bilinmeyen erişimci, `E0050` iki kez tanımlı erişimci, `E0051` getter yalnız `self` alır, `E0052` setter `self` ve bir değer alır, `E0053` property yok, `E0054` setter yok, `E0055` getter yok, `E0056` yer değil.
- Testler: `e2e_properties`, `e2e_property_errors`.

Faz 2.4'te karar: swizzle property'leri gövdeli. Generic bir `impl`'in gövdeleri bağımlı crate'te yerelde özelleştirildiği için SPIR-V'de de çalışıyor, ayrı bir `![lang]` işlemi gerekmedi.

### Faz O — `Option` ve `Result`'ı `core`'a taşıma — ✅

`?T` ve `<T ! E>` yazımı kaldı; derleyici bunları `core/src/option.qw`'daki generic `variant`'lara (`type::Option`, `type::Result`) çözer. Derleyicide `Option`/`Result` `TypeKind`'ı, `OptionSome`/`OptionNone` ifadeleri ve MIR'deki örtük sarma kalmadı.

1. ✅ **HIR `variant`.** `TypeKind::ItemVariant { cases, path }`, `Thing::Case(name, payload, lang)`; yük yoksa `()`, tek değerse tip, çoksa anonim tuple. İfadeler: `VariantNew`, `VariantCtor` (yalnızca çağrılır), `VariantIs`, `VariantPayload`, `Trap`. Generic özelleştirme ve `.qwu` mevcut yollarla.
2. ✅ **`match`.** hir_gen'de gizli bir yerel üzerinde `if` zincirine iner; `_`, bağlama, durum desenleri (adla ya da yolla), değer desenleri (`PartialEq`), kapsayıcılık denetimi. E0057–E0059.
3. ✅ **`?` ve `!!`.** `case::` anahtarlarıyla; `!!` değer yokken MIR `Terminator::Trap`'e (LLVM `llvm.trap`, SPIR-V `OpUnreachable`) iner. E005a, E005b.
4. ✅ **Genel düzen.** İki durumlu varyantlar `encode_two_case` ile niche kullanır (`?&T` 8, `?bool` 1 bayt); üç ve fazlası `Tagged { tag, union }`. `niche.rs` birim testleri varyantlarla.
5. ✅ **Taşıma.** `if c { v }`, değerli/değersiz döngüler ve `?T` adlı parametreler HIR'de `Some`/`None` yapıcılarına açılır (`VariantLow::fit`). `type::` anahtarlı generic tipler trait'lerden önce indirilir. Hata mesajları örnekleri `?T` / `<T ! E>` diye yazar.

Açık: SPIR-V'de üç ve fazla durumlu varyantların birleşim düzeni (mantıksal adreslemede `union` yok) doğrulanmadı.

### Faz 2 — Vektör, matris, swizzle, GLSL.std.450 — ✅

İlk uygulama (2026-12-11, commit edilmedi) reddedildi. Davranışı `core::gpu`'ya değil `[T * N]`'e bağladı ve derleyiciye istisnalar ekledi: tipi çağırarak kurulum, harf dizisine bakan swizzle, `[[T * R] * C]`'nin her yerde matris sayılması, `BuiltinMethod::Math`, `low_lval`'da rvalue kolu, ayrı `gpu` crate'i.

#### Kural

**Derleyicide ve dilde istisna yok.** `[T * N]` hiçbir şey kazanmaz. Vektör ve matris davranışının tamamı `core::gpu` kaynağında, dilin sıradan kurallarıyla ve `![lang]` bağlarıyla yazılır.

```qw
// core/src/gpu/mod.qw
generic<T = f32> {
	![lang = "type::vec3"]
	pub struct vec3 { pub x: T; pub y: T; pub z: T; }

	// Aynı generic bloğundaki kardeş tip çıplak yazılır: `vec3`, `vec3<T>` değil
	![lang = "type::mat3"]
	pub struct mat3 { pub c0: vec3; pub c1: vec3; pub c2: vec3; }
}

generic<T> {
	impl vec3<T>: Add<vec3<T>> {
		type Output = vec3<T>;
		![lang = "fn::vec::add"] fun add(self, rhs: vec3<T>) -> vec3<T>;
	}

	impl vec3<T> {
		pub fun new(x: T, y: T, z: T) -> vec3<T> { vec3::<T> { x: x, y: y, z: z } }
		![lang = "fn::vec::dot"] pub fun dot(self, o: vec3<T>) -> T;
	}
}

pub using dvec3 = vec3<f64>;
pub using ivec3 = vec3<i32>;
```

- `type::vecN`: N alan, hepsi aynı skaler tip; MIR'da `Vector(T, N)`. Alanlar gerçek alan olduğu için `v.x`, `v.x = 1.0` ve `vec3 { x: .., y: .., z: .. }` mevcut kurallarla çalışır.
- `type::matN`: N alan, hepsi `vecN`; MIR'da `Matrix { col, cols }`.
- Layout farkı belgelenir (`vec3<f32>` 16 bayt, 16 hizalı).
- QW'de yazılabilen her şey QW'de yazılır (ör. `mat3`'ün `mat4`'ten alınması alanlarla); `fn::` yalnızca donanım işlemi gereken yerlerde.

#### Adımlar

| # | İş | Not |
|---|---|---|
| 2.0 ✅ | **Geri alma** (2026-12-11 yapıldı; ayrıca `TypeLow`'daki `[[T * R] * C]` → `Matrix` tespiti kaldırıldı). hir_gen: `expr_p/vector_p.rs`, `ExprKind::{Construct, Swizzle, Math}`, HIR `MathOp`, `BuiltinMethod::Math`, `low_call`/`low_member`/`low_index`/operatör/`infer_p` kancaları, `low_lval` rvalue kolu, E003d–E003f. mir_gen: `expr_p/vector_p.rs`, `low_assign` swizzle kolu. `gpu/` dizini, `qwc_config`/`qwc_deps`'teki `gpu` varsayılan bağımlılığı, release paketindeki `gpu`, `compile.rs`'deki sabit `-lm`, testler, `TypeSystem.md` bölümü. | Kalanlar: MIR `Vector`/`Matrix` ve `Construct`/`Extract`/`Shuffle`/`Math` ifadeleri, LLVM `math_p.rs`, SPIR-V tip ve GLSL.std.450 kodu, vektör işaret/negatif düzeltmeleri. Bunlar `fn::` çağrılarının hedefi. Faz C'den önce yapılır |
| 2.1 ✅ | `type::vec2..4`, `type::mat2..4` doğrulaması ve `TypeLow`'da `Vector`/`Matrix`'e düşürme | K9 |
| 2.2 ✅ | `fn::vec::…`, `fn::mat::…` anahtarları, imza doğrulaması, mir_gen tablosu: `add sub mul div rem neg splat`, `mul_vec vec_mul mul transpose`, `dot cross length normalize distance reflect`, bileşen bazlı `fn::float::…` (vektör sürümleri), `fn::float::to_bits` / `fn::int::bits_to_float` | — |
| 2.3 ✅ | `core::gpu` kaynağı: tipler, takma adlar (her tip bir kez), `init` kurucuları (`splat`, `from_xyz` …), `From` impl'leri (`mat3: From<mat4>`), operatör impl'leri (`Add`, `Mul<T>`, `Mul<vec4>` for `mat4`, `Neg`, `AddAssign` …, `Index<usize>` sütun) | Dilde aşırı yükleme yok: farklı isimli `init`'ler ve trait impl'leri |
| 2.4 ✅ | Çok bileşenli swizzle ve `rgba`/`stpq` adları: `core::gpu`'da betikle üretilmiş property'ler (Faz P) | K11 |
| 2.5 ✅ | Testler ve belgeler | — |

#### Kararlar (2026-12-11 onaylandı)

- **K10 — skaler float matematiği.** `std::math`'teki yazılım uygulamaları `core`'a `fn::float::…` olarak taşınır. libm gereksinimi derleyiciye sabit yazılmaz: `core`'un `qw.conf`'u hedefe göre bağlama kütüphanesi bildirir ya da libm olmayan hedeflerde QW gövdeleri kalır.
- **K11 — çok bileşenli swizzle.** Genel bir *property* (get/set) dil özelliği ayrı bir faz olarak eklenir. Swizzle'lar ve `rgba`/`stpq` adları `core::gpu`'da betikle üretilmiş property'ler olur.
- **K13 — `TypeMatch`'te `[T * N]` uzunluk karşılaştırması.** Genel tip eşitliği düzeltmesi olarak kaldı; testleri `e2e_simd_vector_same_length_matches` ve `e2e_simd_vector_length_mismatch_error`.

**Testler:**
- `check_err`: `[f32 * 3]` üzerinde `.xy`, `[f32 * 3](..)`, `.dot(..)` hata vermeli.
- `compile_and_run` (LLVM): struct init, alanlar, `init`'ler, operatör impl'leri, `m * v`, `mat3::from(m4)`, matematik, GGX/Schlick.
- `shader_e2e` (`spirv-val`): aynı program; `OpTypeVector`/`OpTypeMatrix`, `OpMatrixTimesVector`, GLSL.std.450.

#### Uygulama notları (2026-12-12)

- **2.1.** `![lang]` bağlarken biçim denetlenir: `vecN` N aynı tipte alan, `matN` N tane `vecN` sütun (`E0060`). `vec3::<S>` gibi skaler olmayan eleman tipte ve ifadede reddedilir (`E0061`). mir_gen bu tiplerin örneklerini `Vector`/`Matrix`'e indirir; LLVM ve SPIR-V sabit vektör/matris değerlerini de üretir.
- **2.2.** HIR `ExprKind::VecMath { op: VecOp, args }`; `Splat` MIR'de `Construct`, diğerleri `Math` olur. Bileşen bazlı aritmetik mevcut `Int/FloatArithmetic`'e eleman tipine göre iner. Bir yanı skaler olan aritmetikte skaler vektöre yayılır; bu yüzden `fn::vec::mul` `v*v`, `v*s` ve `s*v` için tek anahtardır. `fn::float::min/max/clamp/abs/sqrt/floor…` vektörlerde de geçerlidir; eleman tipi uymazsa `E0062`.
- **2.3.** `core/src/gpu/mod.qw`: tipler, `d/i/u/bvecN` ve `dmatN` takma adları, operatör impl'leri, `new`/`splat`/`extend`, `mat3: From<mat4>`, `transpose`, `identity`, sütun `Index`/`IndexMut`. Dilde `init` yerine `new` kullanıldı. Derleyicide genel düzeltmeler: varsayılan argümanlı yol (`vec3::new`), bağımlılıktaki generic tipin yol öneki, bağımlılıktaki somut impl'lerin örnek eşleşmesi (`TypeMatch::same_instance`), `2.0 * v` için literalin sınıfındaki tiplerden impl'i olanın seçilmesi, `m[1].y = x` için iç indeksin `IndexMut` alması (`low_place`).
- **2.4.** `core/gen/swizzle.py` → `core/src/gpu/swizzle.qw`. Tekrarsız swizzle'lar yazılabilir (`v.:zx = ...`). SPIR-V'de generic `impl` metotlarının `&mut self` gizli uzayları artık örneklenir (`HiddenSpace::hidden_of`): tip parametrelerini dolduran örnek `Template` bayrağını korur.
- **Sınırlar.** SPIR-V'de `m[i]` yok (fonksiyon referans döndüremez; sütunlar `.c0`…), `identity()` ve LLVM'deki `floor/ceil/sin/cos` gibi somut gövdeli `core` fonksiyonları SPIR-V'de `cfg` ile kapalı: bağımlılıktaki generic olmayan gövdeler SPIR-V modülüne alınmıyor. `[T * N]` hiçbir vektör işlemi kazanmaz.
- **Testler:** `e2e_gpu_vectors_and_matrices`, `e2e_gpu_swizzle`, `e2e_gpu_ggx_schlick`, `e2e_gpu_errors`, `e2e_simd_vector_has_no_gpu_methods`, `spirv_gpu_vectors_and_matrices`, `spirv_gpu_ggx_schlick`.

### Faz 3 — Stage I/O, built-in'ler, push constant, layout — ✅ tamamlandı (2026-12-12)

Uygulama notları:
- Sözdizimi (karar 2026-12-12):
  - Parametre attribute'u adın önünde: `fun fs_main(![loc = 0] uv: vec2, ![push_constant] pc: Params)`.
  - Tek çıktının attribute'u dönüş tipinde: `-> ![loc = 0] vec4`. Birden çok çıktı için alanları attribute'lu bir struct döndürülür.
  - İş grubu boyutu `![compute(64, 1, 1)]`; eksik boyutlar 1 sayılır.
  - Attribute'lar `loc = N`, `builtin: ad`, `push_constant`, `group = N` + `binding = N`, `flat`, `no_perspective`, `invariant`. Parser'a bunun için `AttrKind::Args` (parantezli ifade listesi) eklendi.
- HIR: değerler öğe tipine değil, `Krate`'teki `shader_meta` yan tablosuna yazılıyor (`IoOwner::{Param, Ret, Field}`, `ShaderMeta::Workgroup`). Tablo `.qwu`'ya serileşiyor (birim sürümü 3). Okuyan kod `qwc_hir_gen/src/item_p/shader_p.rs`.
- Hata kodları:
  - E0063: attribute'un argümanı yanlış.
  - E0064: bilinmeyen built-in.
  - E0065: pipeline attribute'u entry point dışında.
  - E0066: birden çok tür, ör. `loc` + `push_constant`.
  - E0067: shader parametresinde attribute yok.
  - E0068: sonucun attribute'u yok, ya da struct'ın bütün alanlarında yok.
- 3.2: `![layout: scalar|std430|std140]` ve `![matrix: row_major|column_major]` struct'ta `TypeAttr` bayrakları olarak tutuluyor. MIR'de `TypeKind::Struct(TypeRng, StructRule)`. Ofset ve adımları `mir::ExplicitLayout` hesaplıyor; iç içe struct kuralı kendisinde yoksa dıştakinden alıyor. Kural yazılmamışsa push constant'ta std430 kullanılıyor. Struct'ın CPU düzeni değişmedi (K7: açık düzen yalnızca host ile paylaşılan bellekte).
- 3.3: `mir::EntryPoint { fun, stage, inputs, outputs, workgroup }`; her değer `IoValue { slot: Param(i) | Ret | RetField(i), ty, kind, interp, invariant }`.
- 3.4: QW fonksiyonu olduğu gibi kalıyor. Entry point adını taşıyan `void()` bir sarmalayıcı (`qwc_cgen_spirv/src/entry_p.rs`) `Input` ve `PushConstant` değişkenlerini okuyor, fonksiyonu çağırıyor ve sonucu (struct ise alan alan `OpCompositeExtract` ile) `Output` değişkenlerine yazıyor. Push constant için açık düzenli ayrı bir struct tipi kuruluyor (`TypeLow::explicit`: `Offset`, `ArrayStride`, `MatrixStride`, `RowMajor`/`ColMajor`, `Block`). Bu tip düz tipe `OpCopyLogical` ile kopyalanıyor.
- 3.5: Arayüz listesi, entry'nin kendi I/O değişkenleri ile çağrı grafiğinde ulaşılan `Private` global'lerden oluşuyor. Grafik üretilmiş SPIR-V modülünden çıkarılıyor.
- 3.6: Fragment'ta `OriginUpperLeft`, `frag_depth` çıktısı varsa `DepthReplacing`; compute'ta `LocalSize` attribute'tan.
- Henüz yok:
  - `group`/`binding` kaynak parametreleri SPIR-V'de hata veriyor (Faz 4).
  - Push constant içinde dizi indeksleme yok: `[T; N]` için GPU'da `Index` yok (Faz 2'deki kısıt).
- 3.7: `core::gpu`'daki gövdesiz, yalnızca SPIR-V'de bildirilen fonksiyonlar `fn::gpu::*`'a bağlı. HIR'de `ExprKind::GpuBuiltin(Builtin)` oluyor, MIR'de `Expr::ReadBuiltin`. SPIR-V'de her built-in için tek bir `Input` değişkeni var (`EntryLow::declare_builtins`). Aynı built-in'i alan entry parametresi de bu değişkeni kullanıyor, bu yüzden arayüzde aynı built-in iki kez geçmiyor. Planda olmayan `front_facing`, `local_invocation_index` ve `num_workgroups` da eklendi.
- 3.8:
  - `discard()`: HIR `GpuDiscard`, MIR `Demote`, SPIR-V'de `OpDemoteToHelperInvocation` ve `DemoteToHelperInvocation` capability'si. rspirv bu komutu yanlışlıkla blok sonlandırıcı sayıyor; bu yüzden bloğa elle ekleniyor.
  - `fwidth`, `dpdx`, `dpdy`: `f32` ve `vecN<f32>` metotları, `FloatFn`/`FloatUnaryOp`'a yeni kollar olarak eklendi.
  - LLVM bunlara ulaşamaz, çünkü `core`'da `cfg(arch = "spirv")` altındalar.
- 3.9, teşhisler:
  - E0069: stage dışı kullanım. `dialect_p.rs` her entry'den çağrı grafiğinde (yalnız bu crate) ulaşılan ifadeleri tarıyor.
  - E006a: aynı yönde aynı `loc`, built-in ya da push constant iki kez kullanılmış.
  - E006b: tip olamaz. Örnekler: `bool` ya da vektör olmayan bir `loc` değeri, `flat`'sız tamsayı fragment girdisi, struct olmayan push constant.
  - E006c: built-in bu stage'in girdisi ya da çıktısı değil.
  - E006d: built-in'in tipi yanlış.

  `qw explain` girdileri eklenmedi.
- Testler:
  - `shader_e2e.rs`:
    - `spirv_stage_io_entry_points`
    - `spirv_explicit_layouts`: std140 ofsetleri, dizi ve matris adımları, `DepthReplacing`, global'in arayüzde olması.
    - `spirv_scalar_layout_and_invariant`
    - `spirv_stage_io_errors`
    - `spirv_stage_builtins_and_derivatives`
    - `spirv_fullscreen_triangle_and_sky`: tam ekran üçgen ve prosedürel gökyüzü; `frag_depth`, `invariant`, `no_perspective`, `mat4`'lü push constant.
    - `spirv_stage_rule_errors`
  - `e2e.rs`: `e2e_shader_stage_functions_are_gpu_only`.
- Kalan kısıtlar:
  - Matris tipli `loc` değerleri, birden çok location kapladıkları için şimdilik reddediliyor (E006b).
  - Stage denetimi bağımlı crate'lerdeki fonksiyonların içine bakmıyor.

| # | İş | Not |
|---|---|---|
| 3.1 | HIR'da parametre ve alan attribute'larını taşı: `ShaderParamKind { Input(loc), Builtin(kind), PushConstant, Resource { group, binding } }`, `Interpolation`, `invariant` | `qwc_hir_gen/item_p`, `qwc_hir/items.rs`; `.qwu` serileştirmesi de güncellenir |
| 3.2 | Struct metadata: `![layout]`, `![matrix]` → MIR `StructInfo`; layout kuralları (`scalar`, `std430`, `std140`) | K7, `qwc_mir_gen/layout.rs` |
| 3.3 | MIR'a `mir::EntryPoint { fun, stage, params, ret_fields, workgroup_size }` | `qwc_mir/symbol.rs` |
| 3.4 | SPIR-V wrapper üretimi: `Input`/`Output`/`PushConstant` global değişkenleri, dekorasyonlar (`Location`, `Flat`, `Invariant`, `BuiltIn`, `Block`, `Offset`, `ArrayStride`, `MatrixStride`, `RowMajor`, `ColMajor`) | K6 |
| 3.5 | Entry point başına call-graph taraması; `OpEntryPoint` interface listesi (SPIR-V 1.4+'te kullanılan bütün global değişkenler) | Bulgu #10 |
| 3.6 | Execution mode'lar: `OriginUpperLeft`, `LocalSize`, `DepthReplacing` | — |
| 3.7 | Built-in fonksiyonlar `core::gpu`'da gövdesiz, `![lang = "fn::gpu::vertex_id"]` gibi bağlı: `vertex_id()`, `instance_id()`, `frag_coord()`, `global_invocation_id()`, `local_invocation_id()`, `workgroup_id()`. Her biri, çağrıldığı entry point için gerekli `Input` değişkenini oluşturur. | K9 |
| 3.8 | `core::gpu::discard()` (`fn::gpu::discard`) → `OpDemoteToHelperInvocation` (1.6'da çekirdekte); `fwidth`, `dpdx`, `dpdy` (`fn::gpu::fwidth` …) | K9 |
| 3.9 | Teşhis: stage dışı kullanım (ör. vertex'te `discard`), çakışan `loc`, `bool` arayüz alanı, desteklenmeyen tip | Yeni `CodedMsg` kodları + `qwc_explain` |

**Testler:** Tek dosyada `vs_main` + `fs_main` + `cs_main` (iki farklı `PushConstants` tipiyle), fullscreen üçgen, prosedürel gökyüzü, `frag_depth`, `flat` + `invariant`. Hata testleri `check_err` ile.

### Faz 4 — BDA ve bindless — ✅ tamamlandı (2026-12-12)

| # | İş | Not |
|---|---|---|
| 4.1 | `TypeKind::RuntimeArray` (K3); `&[T]` / `&mut [T]` kaynak parametreleri → `StorageBuffer` + `Block` sarmalayıcı struct; `.len()` → `OpArrayLength` | — |
| 4.2 | `BufPtr<T>` (`core::gpu`, `type::BufPtr`): `u64` ↔ `BufPtr` (`OpConvertUToPtr` / `OpConvertPtrToU`), `uvec2` → `u64` bitcast; erişimlerde `Aligned` memory operand; `PhysicalStorageBufferAddresses` capability ve `PhysicalStorageBuffer64` addressing | Space 5 |
| 4.3 | `BufPtr<[T]>` indeksleme `trait::Index` / `trait::IndexMut` impl'leriyle; `BufPtr<T>` alanlarına erişim `trait::Deref` impl'iyle (`*p`, `p.field`). İkisi de `core::gpu`'da yazılır, gövdeleri `fn::gpu::bufptr_*` lang fonksiyonları; derleyicide `BufPtr`'a özel kod yok | K9 |
| 4.4 | Görüntü tipleri (`core::gpu`, her biri `type::…` ile bağlı): `Texture2D`, `TextureCube`, `Sampler`, `SampledTexture2D`, `SampledTextureCube`, storage image (`RWTexture2D<fmt>`) | `OpTypeImage`, `OpTypeSampler`, `OpTypeSampledImage` |
| 4.5 | Kaynak dizileri: `[SampledTexture2D]` → `OpTypeRuntimeArray` + `RuntimeDescriptorArray` | — |
| 4.6 | `core::gpu::nonuniform(i)` (`fn::gpu::nonuniform`) → `Decoration::NonUniform` (indekse, erişim zincirine ve yüklenen değere); ilgili capability'ler | K9 |
| 4.7 | Texture metodları: `sample`, `sample_lod`, `sample_lod_offset`, `sample_grad`, `fetch`, `size`, `gather`, `sample_cmp` | — |
| 4.8 | K5'in doğrulanması: kaynak parametresi alan bir yardımcı fonksiyon testi; `spirv-val` reddederse `always_inline` pass'i | — |

**Testler:** BDA + push constant + bindless `SampledTexture2D[]`, `nonuniform`, `RuntimeArray` uzunluğu, her texture metodu için ayrı bir test.

#### Uygulama notları: 4.1–4.3 (2026-12-12)

- **Kaynak parametreleri.** `![group, binding]` taşıyan bir parametrede adres uzayı yazılmamışsa referans tipinden çıkarılır. `&T` (dilim değil) `Uniform` (std140) olur, `&mut T`, `&[T]` ve `&mut [T]` ise `StorageBuffer` (std430). Paylaşılan referans `NonWritable` alır. Referans olmayan kaynak parametresi E006b verir.
- **Entry sarmalayıcısı kalktı.** Kaynak değişkenleri işaretçi olarak bir fonksiyon çağrısından geçemiyordu (`spirv-val`: "Invalid storage class for pointer operand"). Bu yüzden entry point'in kendisi `void()` olarak üretiliyor: prolog girdileri ve push constant'ı yükleyip parametrelere bağlıyor, her `return` çıktıları yazıyor. Değişkenler fonksiyonlardan önce kuruluyor (`EntryLow::declare_io`).
- **Yardımcı fonksiyonlar (K5).** Bu adımda `StorageBuffer` işaretçisi alan fonksiyonlar `VariablePointersStorageBuffer` ile, `Uniform` işaretçisi alanlar ise bir hatayla ele alınmıştı. 4.8'deki inliner ikisinin de yerini aldı.
- **Açık layout.** Düz tip, açık layout'lu kopyasından önce kuruluyor. Böylece rspirv'in tip tekilleştirmesi `Function` değişkenine `Offset` taşıyan bir tip vermiyor. İki tip aynı id'ye düşerse `OpCopyLogical` atlanıyor.
- **`BufPtr<T>`** derleyicide hiç özel kod olmadan `core::gpu`'da yazıldı: `struct BufPtr { raw: ^:5 mut T; }`, `from_addr(u64)`, `addr()`, `Deref`/`DerefMut` ve `BufPtr<[T]>` için `Index`/`IndexMut`. Plandaki `type::BufPtr` / `fn::gpu::bufptr_*` lang anahtarlarına gerek kalmadı. Derleyiciye yalnızca genel kurallar eklendi:
  - SPIR-V'de tamsayı ↔ işaretçi dönüşümü yalnızca `PhysicalStorageBuffer` için var (`OpConvertUToPtr`/`OpConvertPtrToU`); bellekten PSB işaretçisi yüklenebiliyor.
  - PSB erişimleri `Aligned` operand'ı alıyor (hizalama `ExplicitLayout`'tan).
  - Modül bir PSB işaretçi tipi kullanıyorsa `PhysicalStorageBuffer64` adresleme modeli ve capability seçiliyor.
  - PSB işaretçileri değer olduğundan fonksiyonlardan döndürülebiliyor. Bu yüzden `deref(&self) -> &:5 T` geçerli.
- **`Deref` / `DerefMut`.** `trait::Deref` artık `fun deref(&self) -> &Output`, yeni `trait::DerefMut` ise `fun deref_mut(&mut self) -> &mut Output`. `x.^` okuma konumunda `Deref`, yazma konumunda (`x.^ = v`, `x.^.f = v`, `x.^.&mut`) `DerefMut` kullanıyor; sonuç her durumda bir yer. Seçim `low_place` üzerinden `Index`/`IndexMut` ile aynı biçimde yapılıyor. `DerefMut` değiştirilebilir bir yer ister (`var`).
- **Genel düzeltmeler:**
  - Başka bir örneğin örneği olan metodun lang anahtarı zincir boyunca izleniyor (gizli uzay örneğinde `.len()` ICE'si).
  - Referans üzerinden indekslenmiş elemanın `.&`'ı referansın adres uzayını alıyor.
  - `p.^[i]` (bir `[T]` yeri) `p` üzerinden indeksleniyor; ham dilim işaretçileri de buna dahil.
- **Bilinen sınırlar (bu adımda değiştirilmedi):**
  - Aynı `generic` bloğunda tanımlanan struct ile `impl X<T>` E002b veriyor; impl'ler ayrı bir blokta yazılıyor (`option.qw` düzeni).
  - `let a: &:3 [f32] = p.^.&;` ayrıştırılamıyor; tip yazılmayan biçim çalışıyor. (4.5'te düzeltildi.)

#### Uygulama notları: 4.4–4.8 (2026-12-12)

- **Görüntü tipleri (4.4).** `core::gpu`'da alansız struct'lar, `type::` anahtarlarıyla bağlı:
  - `Texture2D`, `TextureCube`, `Sampler`, `SampledTexture2D`, `SampledTextureCube` ve `RWTexture2D<F>`.
  - `F`, `core::gpu::format`'taki işaretçi tiplerden biri: `rgba8`, `rgba8_snorm`, `rgba16f`, `rgba32f`, `r32f`, `r32ui`, `r32i` (`type::format::*`).
  - Biçimleri lang bağlamada doğrulanıyor (alansız struct, E0060). `RWTexture2D`'nin argümanı bir format olmalı (E006e).
  - MIR'da `TypeKind::Image(ImageDesc)`, `Sampler` ve `SampledImage`.
  - Kaynak parametresi olarak değerle alınıyor: `UniformConstant` değişkeni olup prologda yükleniyor.
  - Vulkan bu tipleri belleğe yazmayı yasakladığından, opak tipli bir `alloca` değişken olarak üretilmiyor. İçine tek kez yazılan değer doğrudan iletiliyor; ikinci yazma açık bir hata veriyor.
- **Kaynak dizileri (4.5).**
  - `&[SampledTexture2D]` ve `&[Texture2D; N]` kaynak parametreleri `UniformConstant` alanında.
  - Runtime array blok sarmalayıcısı ve `ArrayStride` almıyor; `RuntimeDescriptorArray` capability'si ekleniyor.
  - `.len()` texture dizisinde açık bir hata veriyor.
  - Ayrıştırıcı düzeltmesi: adres alanı ifadesi artık `[`'yı indeksleme olarak okumuyor (`&:8 [T]`).
- **`nonuniform` (4.6).** Bir Op anahtarı (`fn::gpu::nonuniform`): `u32`, `i32` ve `usize` üzerinde `x.nonuniform()`.
  - Generic fonksiyonlarda argüman çıkarımı olmadığı için metod biçimi seçildi.
  - HIR `GpuNonUniform`, MIR `Expr::NonUniform` olarak taşınıyor. SPIR-V'de `OpCopyObject` + `NonUniform` üretiliyor; dekorasyon dönüşümlere, erişim zincirlerine ve yüklemelere yayılıyor.
  - Capability'ler: `ShaderNonUniform`, sonra eleman tipine göre `SampledImage`/`StorageImage`/`StorageBuffer` `ArrayNonUniformIndexing`.
- **Texture metodları (4.7).** `fn::tex::*` Op anahtarları → HIR `ExprKind::Texture { op: TexOp, args }` → MIR `Expr::Texture`.
  - Metodlar: `sample`, `sample_lod`, `sample_lod_offset`, `sample_grad`, `sample_cmp`, `gather`, `fetch`, `size` ve storage image için `load`/`store`.
  - `sample` ile `sample_cmp` yalnızca fragment'ta (E0069).
  - `sample_lod_offset`'in offset'i ve `gather`'ın bileşeni sabit olmalı. Sabit bileşenlerden kurulan vektör artık `OpConstantComposite`.
  - Sampled texture'da `fetch` ve `size` `OpImage` ile görüntüyü çıkarıyor; `size` `ImageQuery` capability'si ekliyor.
- **Inline (4.8).** `spirv-val`, `Uniform` işaretçisini bir çağrıya geçirmeyi reddediyor (`StorageBuffer` için de `VariablePointersStorageBuffer` gerekiyordu). Bu yüzden `Uniform`/`StorageBuffer` işaretçisi alan ya da döndüren her fonksiyon ayrı üretilmiyor; her çağrının yerine gövdesi yazılıyor (`inline_p.rs`):
  - Değişkenleri çağıranın ilk bloğunda, gömülen fonksiyon başına bir kez açılıyor.
  - Birden çok `return` tek turluk bir döngüden çıkış olur, sonuç `OpPhi` ile toplanır.
  - Gömülen çağrı içeren bir döngü başlığı `OpLoopMerge`'ü kendi bloğunda tutar.
  - Kendini çağıran böyle bir fonksiyon hata verir.
  - Doku dizilerinin (`UniformConstant`) işaretçileri ise çağrıya geçebiliyor; onlar gömülmüyor.

### Faz 5 — Referans shader paketi — ✅ tamamlandı (2026-12-13)

Yedi referans shader QW ile sıfırdan `tests/shaders/*.qw` altında yazılır; `shader_e2e.rs` bunları tek tek derleyip `spirv-val --target-env vulkan1.3` ile doğrular. Birbirinden bağımsız oldukları için önceki fazlar bitince sırayla eklenebilir.

1. `fullscreen.vert`: sabit `[vec2; 3]` dizisi, `vertex_id`.
2. `fullscreen_blit.frag`: bindless `SampledTexture2D[]`, `nonuniform`, push constant.
3. `debug_grid.frag`: BDA ile sahne verisi, `row_major mat4`, `fwidth`, `discard`, `frag_depth`.
4. `skybox.vert` / `skybox.frag`: `SampledTextureCube[]`, `mat4`.
5. `pbr.vert`: birden çok BDA buffer, skinning döngüsü, `invariant`, `instance_id`.
6. `pbr.frag`: cluster döngüleri, `gather`, `fetch`, `size`, `sample_lod`, `fwidth`, tam PBR matematiği.
7. `smaa_edge.frag` / `smaa_blend.frag`: `sample_lod_offset`, `discard`, `for`/`break`.

#### Uygulama notları (2026-12-13)

- Dosyalar: `tests/shaders/{fullscreen, fullscreen_blit, debug_grid, skybox, pbr_vert, pbr_frag, smaa}.qw`.
  - Vertex ve fragment aşaması aynı dosyada.
  - `shader_e2e.rs`'deki `reference_*` testleri her birini `include_str!` ile derliyor, `spirv-val`'dan geçiriyor ve beklenen komutları arıyor.
- Ortaya çıkan eksikler:
  - Matris dizisi tutan runtime array blok sarmalayıcısı `ColMajor`/`MatrixStride` almıyordu (BDA ile `[mat4]`). `matrix_member` artık struct üyelerinde ve blok sarmalayıcısında ortak.
  - `for` döngüsü yoktu (E005f). Eklenenler:
    - `core::iter`'de `Range<T>` (`type::Range`) ve `Iterator` (`trait::Iterator`, `fun next(&mut self) -> ?Item`).
    - Her tamsayı tipi için `Range` impl'i.
    - `a..b` bir `Range` kurar.
    - `for` HIR'da `loop` + `next()` + `Some` testi olarak açılır.
    - `..=` hâlâ desteklenmiyor.
  - Trait impl kontrolü, `?Item` gibi bir generic örneğinin içindeki associated type'ı eşleştiremiyordu. `TypeMatch::same_instance_with` artık bunları hesaba katıyor.
- `for`'un `else` bloğu, `while`'daki gibi hâlâ tanımsız (bkz. Faz 0'daki açık soru).

### Faz 6 — Sonraki adımlar (bu planın kapsamı dışında)

- Compute ekleri: `Workgroup` bellek, `barrier()`, atomik işlemler, subgroup işlemleri.
- Lavapipe üzerinde çalıştırma testi: compute shader'ı gerçekten çalıştırıp çıktı buffer'ını kontrol etmek.
- DXIL ve Metal backend'leri: aynı MIR ve `EntryPoint` metadata'sı üzerinden.

---

## 3. Riskler

| Risk | Etki | Önlem |
|---|---|---|
| `Ptr` değişikliği (0.1) çok dosyaya dokunuyor | Büyük ve çakışmaya açık bir diff | Önce mekanik değişiklik (`pointee: None`), ardından pointee'yi dolduran ayrı bir commit |
| Generic varsayılan parametreler (Faz G) resolve ve specialize kodunu etkiliyor | Faz 2'yi geciktirebilir | Faz G tamamlandı; `vec3<f64>` gibi kullanımlar için risk kalmadı |
| Swizzle ile struct alan erişimi çakışabilir | Belirsiz isim çözümü | Swizzle yalnızca `Vector` tipi alıcılarda denenir |
| `spirv-val` sürüm farkları (yerel ve CI) | CI'da sahte hatalar | CI'da sabitlenmiş bir `spirv-tools` sürümü kullanılır |
| İki farklı struct varyantı (K7) tip kimliğini karıştırabilir | Hatalı `OpStore` tipleri | Varyantlar arası kopyalama için `OpCopyLogical` (SPIR-V 1.4+) |

---

## 4. Tamamlanma ölçütü

Her fazın sonunda:
1. `cargo self-test` geçer (clippy `-D warnings` hem varsayılan hem `--all-features`; bütün testler; `deny` ve `audit`).
2. O fazdaki bütün `shader_e2e` testleri `spirv-val --target-env vulkan1.3` ile geçer.
3. LLVM e2e testlerinde gerileme yoktur.
4. Commit mesajı Conventional Commits biçimindedir, ör. `feat(mir,mir_gen,spirv): structured control flow merge info`.
