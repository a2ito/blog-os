# ページングの実装

> 元記事：[Paging Implementation](https://os.phil-opp.com/paging-implementation/)

前の章の最後で、レベル 4 のページテーブルが物理アドレス `0x1000` にあると分かった。
しかし、カーネルのコードは仮想アドレスしか使えないので、その場所を読み書きできなかった。
この章では、まずこの問題を解き、ページテーブルをたどって仮想アドレスを物理アドレスに変換する。
そのうえで、新しいページを自分でマップするところまで進む。

## ページテーブルに届く仮想アドレスを用意する

ページテーブルを読み書きするには、そのテーブルが置かれたフレームを指す仮想アドレスが要る。
つまり、ページテーブルのフレームそのものを、どこかのページにマップしておく必要がある。
問題は、どのページにどうマップするかである。
主な方法を比べると次のようになる。

| 方法 | やり方 | 弱点 |
| --- | --- | --- |
| **恒等マップ** | 物理アドレスと同じ値の仮想アドレスにマップする | 仮想アドレス空間のあちこちが埋まり、大きな連続した範囲を確保しにくくなる |
| **固定オフセットでのマップ** | ページテーブルのフレームだけを、物理アドレスに決まった値を足した仮想アドレスにマップする | ページテーブルを作るたびに、その分のマップも作る必要がある |
| **物理メモリ全体のマップ** | すべてのフレームを、物理アドレスに決まった値を足した仮想アドレスにマップする | 物理メモリの量に応じて、マップのためのページテーブルが要る |
| **一時的なマップ** | 恒等マップしたレベル 1 のテーブルを一つ用意し、触りたいテーブルのフレームをそのときだけマップする | テーブルに触るたびにマップを作り直す必要があり、手間がかかる |
| **再帰的ページテーブル** | レベル 4 のテーブルの一つのエントリに、そのテーブル自身のフレームを入れる | アドレスの計算が込み入り、仕組みを理解しにくい |

物理メモリ全体をマップする方法では、物理アドレス `p` のメモリに、仮想アドレス `オフセット + p` で触れられる。
ページテーブルに限らず、どのフレームにも同じ計算で届くので、扱いがいちばん単純である。
マップのためのテーブルが要るという弱点も、大きなページを使えば小さく抑えられる。
x86_64 では使える仮想アドレス空間が 256TiB あるので、物理メモリ全体を一か所に置いても、空間が足りなくなる心配はまずない。
元記事に従って、本書ではこの方法を使う。

## ブートローダに物理メモリをマップさせる

ページテーブルを作るにはページテーブルを読み書きできる必要があるので、物理メモリ全体のマップをカーネル自身が最初に作ることはできない。
ここでは、カーネルを起動する前のブートローダに作らせる。
使っている `bootloader` クレートには、そのための `map_physical_memory` という機能がある。

Cargo.toml

```toml
[dependencies]
bootloader = { version = "0.9", features = ["map_physical_memory"] }
```

この機能を有効にすると、ブートローダは物理メモリ全体を仮想アドレス空間のどこかにマップし、その先頭の仮想アドレスをカーネルに伝える。
`bootloader` には、もう一つの方法である再帰的ページテーブルを作る `recursive_page_table` という機能もある。

マップした場所の情報は、ブートローダがカーネルに渡す `BootInfo` という構造体に入っている。
この章で使うフィールドは次の二つである。

- **`physical_memory_offset`**：物理メモリ全体をマップした先頭の仮想アドレス。物理アドレスにこの値を足すと、その物理アドレスに届く仮想アドレスになる
- **`memory_map`**：物理メモリのどの範囲が使われていて、どの範囲が空いているかの一覧（**メモリマップ**）。この章の後半で、空いているフレームを探すのに使う

## entry_point! でエントリポイントの型を検査する

ブートローダは、エントリポイントの `_start` を呼ぶときに、引数として `BootInfo` への参照を渡している。
これまでの `_start` は引数を宣言していなかったので、受け取っていなかっただけである。

`_start` に `&'static BootInfo` の引数を書き足すこともできるが、そうするとブートローダとの約束が関数の型に表れない。
`_start` は `extern "C"` の関数としてブートローダから呼ばれるので、引数の型を書き間違えてもコンパイラは気付けない。
そこで、`bootloader` クレートの `entry_point!` マクロを使う。

src/main.rs

```rust
use blog_os::println;
use bootloader::{BootInfo, entry_point};
use core::panic::PanicInfo;

// _start を自分で書く代わりに、型を検査してくれるマクロでエントリポイントを定める
entry_point!(kernel_main);

/// ブートローダから呼ばれるカーネルの本体
fn kernel_main(boot_info: &'static BootInfo) -> ! {
    // ...
}
```

`entry_point!` は、ブートローダから呼ばれる `_start` をマクロの側で作り、そこから渡した関数を呼ぶ。
そのとき、渡した関数が `fn(&'static BootInfo) -> !` の型であることをコンパイル時に検査する。
`kernel_main` はふつうの Rust の関数でよく、`extern "C"` や `#[unsafe(no_mangle)]` は要らない。

`cargo test --lib` で使う lib.rs 側のエントリポイントも、同じマクロに置き換える。

src/lib.rs

```rust
#[cfg(test)]
use bootloader::{BootInfo, entry_point};

// ...

#[cfg(test)]
entry_point!(test_kernel_main);

/// `cargo test --lib` のエントリポイント
#[cfg(test)]
fn test_kernel_main(_boot_info: &'static BootInfo) -> ! {
    init();
    test_main();
    hlt_loop();
}
```

これでカーネルのコードが `bootloader` クレートを使うようになったので、第2章から出ていた、`bootloader` を依存に入れているのに使っていないという警告が消えた。

## レベル 4 のテーブルに触れる

### 物理アドレスから仮想アドレスを作る

ページングに関わるコードは、新しく `memory` モジュールにまとめる。

src/lib.rs

```rust
pub mod gdt;
pub mod interrupts;
pub mod memory;
pub mod serial;
pub mod vga_buffer;
```

最初に、いま有効なレベル 4 のテーブルへの参照を作る関数を書く。

src/memory.rs

```rust
use bootloader::bootinfo::{MemoryMap, MemoryRegionType};
use x86_64::{
    PhysAddr, VirtAddr,
    structures::paging::{
        FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PhysFrame, Size4KiB,
    },
};

// ...

/// いま有効なレベル 4 ページテーブルへの可変参照を返す。
///
/// # Safety
/// `init` と同じ。
unsafe fn active_level_4_table(physical_memory_offset: VirtAddr) -> &'static mut PageTable {
    use x86_64::registers::control::Cr3;

    let (level_4_table_frame, _) = Cr3::read();

    // 物理アドレスに、物理メモリをマップした先頭の仮想アドレスを足すと、その物理アドレスを指す仮想アドレスになる
    let phys = level_4_table_frame.start_address();
    let virt = physical_memory_offset + phys.as_u64();
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();

    unsafe { &mut *page_table_ptr }
}
```

前の章と同じく CR3 からレベル 4 のテーブルの物理アドレスを読み、それに `physical_memory_offset` を足して仮想アドレスにする。
x86_64 クレートの `PageTable` は、512 個のエントリを持つページテーブルの形をした型である。
仮想アドレスを `PageTable` へのポインタに変え、可変参照にして返す。

この関数が unsafe なのは、呼び出し側が二つのことを保証する必要があるからである。
一つは、物理メモリ全体が本当に `physical_memory_offset` からマップされていること。
もう一つは、この関数を一度しか呼ばないことである。
二度呼ぶと、同じテーブルへの `&mut` が二つできてしまい、Rust の借用の規則が破れる。

### edition 2024 での unsafe fn

関数の最後の `&mut *page_table_ptr` は、生ポインタの参照外しなので unsafe な操作である。
edition 2024 では、unsafe fn の中でも unsafe な操作を `unsafe {}` で囲むことが求められ、囲まないと `unsafe_op_in_unsafe_fn` のリントで警告になる。
関数が unsafe であること（呼び出し側が守る約束）と、本体の中のどこが unsafe な操作か、を分けて示すための規則である。
元記事のコードも、unsafe fn の中の unsafe な操作を `unsafe {}` で囲んでいる。
本書でも、この章以降の unsafe fn の中の unsafe な操作はすべて `unsafe {}` で囲む。

## アドレスを変換する

### テーブルをたどる手順

レベル 4 のテーブルに触れられれば、前の章で説明した手順で仮想アドレスを変換できる。
各段のエントリから次の段のテーブルの物理アドレスを読み、`physical_memory_offset` を足して仮想アドレスにし、そのテーブルを読む。
これをレベル 1 まで繰り返せば、マップ先のフレームが分かる。

この手順を自分で書くこともできるが、大きなページ（エントリの HUGE_PAGE フラグ）の場合分けなどを含めると手間がかかる。
x86_64 クレートには、物理メモリ全体をマップした場合のための `OffsetPageTable` 型が用意されているので、これを使う。

### OffsetPageTable を作る

src/memory.rs

```rust
/// 新しい OffsetPageTable を作る。
///
/// # Safety
/// 物理メモリ全体が、仮想アドレス `physical_memory_offset` から始まる範囲に
/// マップされていなければならない。また、`&mut` 参照の重複を避けるため、一度しか呼んではならない。
pub unsafe fn init(physical_memory_offset: VirtAddr) -> OffsetPageTable<'static> {
    unsafe {
        let level_4_table = active_level_4_table(physical_memory_offset);
        OffsetPageTable::new(level_4_table, physical_memory_offset)
    }
}
```

`OffsetPageTable::new` は、レベル 4 のテーブルへの可変参照と `physical_memory_offset` を受け取る。
`OffsetPageTable` は、ページテーブルをたどる処理を受け持つ `Translate` トレイトと、マップを作ったり消したりする `Mapper` トレイトを実装している。
`active_level_4_table` は外から呼ばせず、この `init` だけを公開する。
そうすれば、`&mut PageTable` が二つできる道は `init` を二度呼ぶ場合に限られ、安全性の約束を `init` 一か所にまとめられる。

`OffsetPageTable::new` 自体も unsafe なので、`active_level_4_table` の呼び出しと一緒に `unsafe {}` で囲んでいる。

### 変換してみる

`Translate` トレイトの `translate_addr` で、いくつかの仮想アドレスを変換して表示してみる。
このトレイトは `x86_64::structures::paging::Translate` にあり、メソッドを呼ぶにはトレイトを `use` で取り込む必要がある。
確かめるためのコードを、`kernel_main` の中で `mapper` を作った後に一時的に足した（最終のコードには残していない）。

src/main.rs（一時的なコード）

```rust
use x86_64::structures::paging::Translate;

let addresses = [
    // VGA テキストバッファのページ
    0xb8000,
    // コードのページのどこか
    0x201008,
    // スタックのページのどこか
    0x0100_0020_1a10,
    // 物理アドレス 0 にマップされた仮想アドレス
    boot_info.physical_memory_offset,
];

for &address in &addresses {
    let virt = VirtAddr::new(address);
    let phys = mapper.translate_addr(virt);
    println!("{:?} -> {:?}", virt, phys);
}
```

結果は次のとおりである（このときは後の節の "New!" を書くコードも動いていて、1 行目の先頭の "Virt" が "New!" で上書きされている）。

![四つの仮想アドレスを物理アドレスに変換した結果](images/ch09-translate.png)

```text
VirtAddr(0xb8000) -> Some(PhysAddr(0xb8000))
VirtAddr(0x201008) -> Some(PhysAddr(0x401008))
VirtAddr(0x10000201a10) -> Some(PhysAddr(0x27ea10))
VirtAddr(0x18000000000) -> Some(PhysAddr(0x0))
```

- VGA テキストバッファの `0xb8000` は、同じ値の物理アドレスに変換された。ブートローダはこのページを恒等マップしている
- コードのページの `0x201008` は、物理アドレス `0x401008` に変換された。仮想アドレスと物理アドレスが一致しない例である
- スタックのページの `0x10000201a10` は、物理アドレス `0x27ea10` に変換された
- 最後のアドレスは `physical_memory_offset` そのもので、値は `0x18000000000` だった。物理メモリ全体のマップの先頭なので、物理アドレス `0` に変換されている

`translate_addr` は `Option<PhysAddr>` を返し、マップされていないアドレスには `None` を返す。

## 新しいマップを作る

### create_example_mapping

ページテーブルを読めるようになったので、今度は書き込んで、新しいマップを作る。
例として、指定したページを VGA テキストバッファのフレーム（物理アドレス `0xb8000`）にマップする関数を書く。
マップできたかどうかは、そのページに書いた文字が画面に出るかで確かめられる。

src/memory.rs

```rust
/// 例として、与えられたページを VGA テキストバッファのフレーム（0xb8000）にマップする
pub fn create_example_mapping(
    page: Page,
    mapper: &mut OffsetPageTable,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) {
    use x86_64::structures::paging::PageTableFlags as Flags;

    let frame = PhysFrame::containing_address(PhysAddr::new(0xb8000));
    let flags = Flags::PRESENT | Flags::WRITABLE;

    // 同じフレームを複数のページにマップすると、同じメモリに別名で触れられるようになるので unsafe
    let map_to_result = unsafe { mapper.map_to(page, frame, flags, frame_allocator) };
    map_to_result.expect("map_to failed").flush();
}
```

`Page` と `PhysFrame` は、それぞれ 4KiB のページとフレームを表す x86_64 クレートの型である。
`PhysFrame::containing_address` は、指定した物理アドレスを含むフレームを返す。
フラグには、マップを有効にする `PRESENT` と、書き込みを許す `WRITABLE` を立てる。

`Mapper` トレイトの `map_to` が、ページテーブルを書き換えてページをフレームにマップする。
`map_to` は unsafe である。
マップ先のフレームがすでに別のページから使われていると、同じメモリを二つの仮想アドレスから書き換えられるようになり、Rust の借用の規則が保証していたことが崩れる。
ここでは VGA テキストバッファは恒等マップでも使われているので、まさに二つめの別名を作っている。
例として画面に書くだけなので、ここではそれを承知で使う。

`map_to` は成功すると `MapperFlush` を返す。
前の章で見たとおり、ページテーブルを変えたら TLB から古い結果を消す必要があり、`flush` がそのページについて `invlpg` を実行する。
`MapperFlush` には `#[must_use]` が付いているので、`flush` を呼び忘れるとコンパイラが警告する。

### フレームアロケータが要る理由

`map_to` の最後の引数 `frame_allocator` は、新しいフレームを用意する役目を持つ。
ページを一つマップするだけでなぜフレームが要るのかは、4 段のテーブルを思い出すと分かる。
マップしたいページの仮想アドレスに対応するレベル 3 からレベル 1 のテーブルが、まだ存在しないかもしれない。
そのときは、新しいテーブルを置くフレームを用意し、上の段のエントリからつなぐ必要がある。

フレームを用意する役目は、x86_64 クレートの `FrameAllocator` トレイトで表す。
最も単純な実装は、常に `None` を返すアロケータである。

src/memory.rs

```rust
/// 常に None を返すフレームアロケータ
pub struct EmptyFrameAllocator;

unsafe impl FrameAllocator<Size4KiB> for EmptyFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        None
    }
}
```

`FrameAllocator` は unsafe なトレイトである。
実装する側は、まだ使われていないフレームだけを返すことを保証する必要がある。
すでに使われているフレームを返すと、そこに新しいページテーブルが書き込まれ、もとの中身を壊してしまう。

このアロケータで足りるかどうかは、マップするページによる。
この章でマップする `0xdeadbeaf000` を前の章の表のように分けると、レベル 4 の添字は 27 になる。
前の章と上の変換で出てきたアドレスのレベル 4 の添字は 0、2、3 で、27 は含まれていない。
元記事によれば、このページについては途中のテーブルがまだ無いので、新しいテーブルを置くフレームが要り、`EmptyFrameAllocator` では `map_to` が失敗する。
元記事ではこの失敗を実際に見せているが、本書では試していない。
元記事によれば、逆に仮想アドレス `0` のページなら、途中のテーブルがすでにあるので `EmptyFrameAllocator` でもマップできる（これも本書では確かめていない）。

### ブートローダのメモリマップからフレームを選ぶ

本当にフレームを返すアロケータを作るには、どのフレームが空いているかを知る必要がある。
それを教えてくれるのが、`BootInfo` のメモリマップである。
メモリマップは物理メモリの範囲の一覧で、範囲ごとに種類が付いている。
ブートローダは、カーネル自身やページテーブル、`BootInfo` などが置かれた範囲を使用中として、空いている範囲を `Usable` として記録している。

src/memory.rs

```rust
/// ブートローダが渡すメモリマップから、使ってよいフレームを順に返すアロケータ
pub struct BootInfoFrameAllocator {
    memory_map: &'static MemoryMap,
    next: usize,
}

impl BootInfoFrameAllocator {
    /// メモリマップからフレームアロケータを作る。
    ///
    /// # Safety
    /// メモリマップが正しく、USABLE と書かれたフレームが本当に未使用でなければならない。
    pub unsafe fn init(memory_map: &'static MemoryMap) -> Self {
        BootInfoFrameAllocator {
            memory_map,
            next: 0,
        }
    }
```

`next` は、次に返すのが `Usable` なフレームのうち何番目か、を覚えておく数である。
`init` が unsafe なのは、渡されたメモリマップが正しいかどうかをこの型では確かめられず、呼び出し側に保証させるからである。

`Usable` なフレームを順に並べるイテレータは、標準のイテレータの組み合わせで書ける。

src/memory.rs

```rust
    /// メモリマップのうち、使ってよい（Usable）フレームを順に返すイテレータ
    fn usable_frames(&self) -> impl Iterator<Item = PhysFrame> {
        let regions = self.memory_map.iter();
        let usable_regions = regions.filter(|r| r.region_type == MemoryRegionType::Usable);
        let addr_ranges = usable_regions.map(|r| r.range.start_addr()..r.range.end_addr());
        // フレームは 4KiB 単位で並んでいる
        let frame_addresses = addr_ranges.flat_map(|r| r.step_by(4096));
        frame_addresses.map(|addr| PhysFrame::containing_address(PhysAddr::new(addr)))
    }
}
```

1. メモリマップの範囲から `Usable` なものだけを残す
2. 各範囲を、開始アドレスから終了アドレスまでの `Range` に変える
3. 各範囲を 4096 バイトおきに区切り、`flat_map` で一続きのアドレスの並びにする
4. 各アドレスを、そのアドレスを含む `PhysFrame` に変える

`allocate_frame` は、このイテレータの `next` 番目のフレームを返し、`next` を一つ進める。

src/memory.rs

```rust
unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let frame = self.usable_frames().nth(self.next);
        self.next += 1;
        frame
    }
}
```

`MemoryMap` の中身をイテレータの状態として構造体に持てれば、毎回作り直さずに済む。
しかし、`impl Iterator` の型は構造体のフィールドに書けないので、呼ぶたびにイテレータを作り直して先頭から `next` 個を読み飛ばしている。
割り当てるたびに読み飛ばす数が増えていくので効率はよくないが、いまは動くことを優先する。

edition 2024 では、戻り値の位置の `impl Iterator` は、引数のライフタイムをすべて捕捉する規則に変わった。
`usable_frames` の戻り値も `&self` の借用を捕捉するので、イテレータが生きている間は `self` を変更できない。
それでも `allocate_frame` で借用エラーにならないのは、`self.usable_frames()` が返すイテレータは一時的な値で、`let` 文の終わりで破棄され、`self.next += 1` の時点ではもう残っていないからである。
実際に、元記事と同じコードのままでビルドが通った。

## "New!" を画面に出す

ここまでの部品を `kernel_main` で組み合わせる。

src/main.rs

```rust
/// ブートローダから呼ばれるカーネルの本体
fn kernel_main(boot_info: &'static BootInfo) -> ! {
    use blog_os::memory::{self, BootInfoFrameAllocator};
    use x86_64::{VirtAddr, structures::paging::Page};

    println!("Hello World{}", "!");
    blog_os::init();

    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    // まだ使われていないページを、VGA テキストバッファのフレームにマップする
    let page = Page::containing_address(VirtAddr::new(0xdeadbeaf000));
    memory::create_example_mapping(page, &mut mapper, &mut frame_allocator);

    // 新しいマッピングを通して、画面に "New!" と書く（文字と色の組を 4 つ、u64 1 つにまとめて書く）
    let page_ptr: *mut u64 = page.start_address().as_mut_ptr();
    unsafe { page_ptr.offset(400).write_volatile(0x_f021_f077_f065_f04e) };

    #[cfg(test)]
    test_main();

    println!("It did not crash!");
    blog_os::hlt_loop();
}
```

前の章で足した CR3 を表示するコードは取り除き、"It did not crash!" の表示は `test_main` の後に移した。

`0xdeadbeaf000` のページを `BootInfoFrameAllocator` を使って VGA テキストバッファのフレームにマップし、そのページを通して画面に書く。
VGA テキストバッファでは、一文字が「文字の ASCII コード」と「色」の 2 バイトで表されるのだった。
書き込む値 `0x_f021_f077_f065_f04e` は、この 2 バイトの組を四つ、`u64` 一つに詰めたものである。
x86 はリトルエンディアンなので、下位のバイトから順にメモリに並ぶ。

| 組 | 文字 | 色 |
| --- | --- | --- |
| `0xf04e` | `0x4e`（N） | `0xf0` |
| `0xf065` | `0x65`（e） | `0xf0` |
| `0xf077` | `0x77`（w） | `0xf0` |
| `0xf021` | `0x21`（!） | `0xf0` |

色の `0xf0` は、上位 4 ビットが背景色、下位 4 ビットが文字色で、白い背景に黒い文字になる。

書く位置は `page_ptr.offset(400)` で、`u64` で 400 個目、つまりページの先頭から 3200 バイト目である。
画面の 1 行は 80 文字で、1 文字 2 バイトなので 160 バイトになる。
3200 を 160 で割ると 20 なので、0 から数えて 20 行目の先頭に書かれる。
その後の `println!` で画面が 1 行スクロールするので、実行した画面では 19 行目に見える。

![新しくマップしたページを通して "New!" と書いた画面](images/ch09-new.png)

白い背景の "New!" が出ている。
`0xdeadbeaf000` というカーネルがもともと使っていなかったアドレスへの書き込みが、作ったマップを通して VGA テキストバッファのフレームに届いたことになる。
途中のテーブルを作るフレームも `BootInfoFrameAllocator` が用意できたので、`map_to` は失敗していない。

`cargo test` を実行すると、テストはすべて `[ok]` になった。

## 元記事との違い

- 元記事は、ページテーブルをたどる変換関数をいったん自分で書き（大きなページには対応しない）、そのあとで `OffsetPageTable` に置き換える。本書は自分では書かず、最初から `OffsetPageTable` を使う
- 元記事は、まず `EmptyFrameAllocator` でページ `0` をマップして "New!" を出し、次に `0xdeadbeaf000` で `map_to` が失敗するところを見せてから `BootInfoFrameAllocator` を作る。本書はこの二つを試さず、`BootInfoFrameAllocator` で `0xdeadbeaf000` をマップするところだけを動かした
- 元記事は、誤って未定義動作を起こさないよう、章の最後で `create_example_mapping` を消す。本書のコードでは、この関数を `memory` モジュールに残している

これで、カーネルは好きなページを好きなフレームにマップできるようになった。
次の章では、この仕組みを使ってヒープ用のページをまとめてマップし、`Box` や `Vec` を使えるようにする。
