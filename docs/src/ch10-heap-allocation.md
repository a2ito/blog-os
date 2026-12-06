# ヒープ割り当て

> 元記事：[Heap Allocation](https://os.phil-opp.com/heap-allocation/)

ここまでのカーネルは、関数のローカル変数と `static` 変数だけで動いてきた。
この章では、実行中に必要な分だけメモリを借りて返す **ヒープ** をカーネルに用意する。
ヒープがあれば、Rust の標準ライブラリでおなじみの `Box`、`Vec`、`Rc` がカーネルの中でも使える。

ヒープの土台になるのは、前の章で作ったページの対応づけ（マッピング）と、物理フレームを配る `BootInfoFrameAllocator` である。
ヒープ用の仮想アドレスの範囲を決め、そこを物理フレームにマップし、その範囲を **アロケータ** に管理させる。
アロケータの中身を自分で書くのは次の章に回し、この章では既存のクレートを使う。

## ローカル変数と static 変数でできないこと

**ローカル変数** は **コールスタック** に置かれる。
コールスタックは関数を呼ぶたびに伸び、関数から戻ると縮む領域で、戻った関数のローカル変数はその時点で消える。
そのため、ローカル変数への参照を関数の外に返すことはできず、Rust ではコンパイルエラーになる。

**static 変数** はプログラムの実行中ずっと同じ場所にあり、どこからでも参照できる。
その代わり、大きさをコンパイル時に決めなければならず、使い終わっても領域を返せない。
書き換えるには、複数の場所から同時に触っても壊れないよう、ロックで包む必要がある。
第3章の VGA テキストバッファへの書き込み役 `WRITER` を `spin::Mutex` で包んだのは、このためである。

どちらの方法でも、「実行してみるまで大きさが分からないデータを、必要な間だけ持つ」ことはできない。
キーボードから受け取った文字列や、増え続けるタスクの一覧がその例である。

## 動的メモリとそのよくある誤り

**動的メモリ** は、実行中にアロケータから領域を借り（**割り当て**、allocate）、使い終わったら返す（**解放**、deallocate）メモリである。
この領域全体をヒープと呼ぶ。
大きさは割り当てるときに決めればよく、解放するまで生き続けるので、関数をまたいで持ち回れる。

手作業で割り当てと解放を書くと、次のような誤りが起きやすい。

- **メモリリーク**：解放し忘れる。領域が戻らず、いつか割り当てに失敗する
- **use-after-free**：解放した後の領域を使う。その領域はすでに別の割り当てに渡っているかもしれない
- **二重解放**：同じ領域を二度解放する。別の割り当てに渡った領域を解放してしまうおそれがある

後の二つは、C などで攻撃に使われてきた種類の脆弱性につながる。

Rust では、ヒープ上の値を `Box` のような型が所有し、所有者がスコープを抜けたときに `Drop` の実装が解放を呼ぶ。
解放した後の値に触るコードは借用チェッカが拒むので、use-after-free と二重解放はコンパイル時に防がれる。
メモリリークは安全なコードでも起こしうる（`Rc` の循環参照など）が、うっかり解放を書き忘れることはない。

ヒープの上に作られた型には、`Box` のほかにも次のようなものがある。

- **`Vec`**：要素数が実行中に変わる配列。容量が足りなくなると、より大きな領域を割り当て直して要素を移す
- **`Rc`**：参照カウント付きのポインタ。複製（`clone`）するとカウントが増え、すべての所有者が手放してカウントが 0 になったときに解放される
- **`String`**、**`BTreeMap`** など：中身を動的メモリに置くコレクション

## alloc クレートを使えるようにする

これらの型は標準ライブラリ `std` に入っているが、本体は **`alloc`** クレートにある。
`alloc` は `core` と同じく OS に頼らないので、`no_std` のカーネルでも使える。
ただし、`core` と同様に自作ターゲット向けにビルドし直す必要があるので、`.cargo/config.toml` の `build-std` に `alloc` を足す。

.cargo/config.toml

```toml
# core と compiler_builtins、alloc を自作ターゲット向けにビルドし直す
build-std = ["core", "compiler_builtins", "alloc"]
```

`alloc` は暗黙にはリンクされないので、使うクレートのルートで `extern crate` を書く。
ライブラリ部分の `src/lib.rs` と、カーネル本体の `src/main.rs` の両方に足す。

src/lib.rs

```rust
#![no_std]
// ...
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

pub mod allocator;
pub mod gdt;
// ...
```

`pub mod allocator;` は、この後で作るヒープまわりのモジュールである。

この状態で `Box::new` を使うと、ビルドが次のエラーで止まった。

```
error: no global memory allocator found but one is required
 = help: link to std or add `#[global_allocator]` to a static item that implements the `GlobalAlloc` trait
```

`alloc` の型は、実際の割り当てを **グローバルアロケータ** に任せる。
グローバルアロケータは、`GlobalAlloc` トレイトを実装した `static` 変数に `#[global_allocator]` 属性を付けて一つだけ指定する。
`std` を使う普通のプログラムでは `std` が OS のアロケータを指定してくれるが、カーネルでは自分で用意しなければならない。

## GlobalAlloc トレイトとアロケータの約束

`GlobalAlloc` は `core::alloc` で定義されているトレイトで、必須のメソッドは二つしかない（定義を抜粋する）。

```rust
pub unsafe trait GlobalAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8;
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout);

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 { ... }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 { ... }
}
```

`alloc` は、引数の **`Layout`** が求める領域を割り当てて、その先頭のポインタを返す。
`Layout` は、割り当てる大きさ（バイト数）と **アラインメント**（先頭アドレスが何の倍数でなければならないか）の組である。
割り当てられなかったときは、ヌルポインタを返して失敗を知らせる。
`dealloc` は、`alloc` が返したポインタと、そのとき渡したのと同じ `Layout` を受け取って領域を解放する。

`alloc_zeroed` と `realloc` には既定の実装がある。
`alloc_zeroed` は `alloc` してから 0 で埋め、`realloc` は新しい領域を `alloc` して中身を写し、古い領域を `dealloc` する。
より速い方法を持つアロケータは上書きしてよい。

トレイト自体もメソッドも `unsafe` になっている理由は、立場によって違う。

- トレイトの実装者は、返す領域がほかの割り当てと重ならず、求められた大きさとアラインメントを満たすことを保証しなければならない。コンパイラはこれを検査できないので、実装が `unsafe impl` になる
- メソッドの呼び出し側は、`dealloc` に `alloc` が返したポインタと同じ `Layout` を渡すといった約束を守らなければならない。そのためメソッドが `unsafe fn` になる

メソッドが `&mut self` ではなく `&self` を取ることにも注意しておく。
グローバルアロケータは `static` 変数であり、どこからでも同時に呼ばれうるので、`&mut` を渡すことができない。
空き領域の記録を書き換えるには、アロケータの内部でロックを取る必要がある。

### 何も割り当てないアロケータ

`GlobalAlloc` の約束を最小限に満たす実装は、常に失敗するアロケータである（説明のためのコードで、ブランチには残していない）。

```rust
pub struct Dummy;

unsafe impl GlobalAlloc for Dummy {
    unsafe fn alloc(&self, _layout: Layout) -> *mut u8 {
        core::ptr::null_mut()
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        panic!("dealloc should be never called")
    }
}

#[global_allocator]
static ALLOCATOR: Dummy = Dummy;
```

`alloc` は常にヌルポインタを返すので、割り当ては必ず失敗する。
割り当てに成功したことが一度も無いので、解放されるものも無く、`dealloc` が呼ばれたらそれ自体が誤りである。
これでも `#[global_allocator]` の要求は満たすので、先ほどのビルドエラーは消える。
実際に割り当てるには、使える領域を用意して、それを管理するアロケータに渡さなければならない。

### 割り当てに失敗したときの処理

`alloc` がヌルポインタを返すと、`Box::new` のような型の側は、割り当て失敗を処理する関数を呼ぶ。
`no_std` の環境でもこの関数には既定の処理（失敗した割り当ての大きさを書いたメッセージでパニックする）があるので、カーネルの側で書く必要はない。
既定の処理が出すメッセージは、次の章でアロケータが領域を使い切ったときに実際に見る。

## カーネルのヒープ領域を用意する

アロケータに渡す領域を作る。
まず、ヒープに使う仮想アドレスの範囲を決める。
ほかの用途とぶつからない範囲ならどこでもよいので、メモリの中身を表示したときに見分けやすい値を選ぶ。

src/allocator.rs

```rust
/// ヒープ領域の先頭の仮想アドレス。ほかの用途と重ならず、見分けやすい値にしておく
pub const HEAP_START: usize = 0x_4444_4444_0000;
/// ヒープ領域の大きさ（100 KiB）
pub const HEAP_SIZE: usize = 100 * 1024;
```

この範囲は、決めただけではまだ使えない。
どの物理フレームにも対応づいていないので、触るとページフォルトになる。
前の章で作った `Mapper` と `FrameAllocator` を使って、範囲のページを一つずつ物理フレームにマップする関数を書く。

src/allocator.rs

```rust
use linked_list_allocator::LockedHeap;
use x86_64::{
    VirtAddr,
    structures::paging::{
        FrameAllocator, Mapper, Page, PageTableFlags, Size4KiB, mapper::MapToError,
    },
};

// ...

/// ヒープ領域のページを物理フレームにマップし、アロケータに渡す
pub fn init_heap(
    mapper: &mut impl Mapper<Size4KiB>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) -> Result<(), MapToError<Size4KiB>> {
    let page_range = {
        let heap_start = VirtAddr::new(HEAP_START as u64);
        let heap_end = heap_start + HEAP_SIZE as u64 - 1u64;
        let heap_start_page = Page::containing_address(heap_start);
        let heap_end_page = Page::containing_address(heap_end);
        Page::range_inclusive(heap_start_page, heap_end_page)
    };

    for page in page_range {
        let frame = frame_allocator
            .allocate_frame()
            .ok_or(MapToError::FrameAllocationFailed)?;
        let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE;
        unsafe { mapper.map_to(page, frame, flags, frame_allocator)?.flush() };
    }

    unsafe {
        ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
    }

    Ok(())
}
```

引数は具体的な型ではなく `impl Mapper<Size4KiB>` と `impl FrameAllocator<Size4KiB>` にしてある。
呼び出し側は前の章の `OffsetPageTable` と `BootInfoFrameAllocator` を渡すが、トレイトを実装していれば何でも受け取れる。

前半のブロックは、ヒープを覆うページの範囲を求める。
最後のバイトのアドレス `heap_end` は、先頭に大きさを足したものから 1 を引いた値である。
`Page::containing_address` でそれぞれを含むページを求め、両端を含む範囲 `Page::range_inclusive` を作る。
100 KiB は 4 KiB のページ 25 枚にちょうど収まる。

ループでは、ページごとに `allocate_frame` で未使用の物理フレームを一つもらう。
`allocate_frame` は `Option` を返すので、`ok_or` でフレームが尽きたときのエラー `MapToError::FrameAllocationFailed` に変え、`?` で呼び出し側に返す。
フラグは、ページが存在すること（`PRESENT`）と書き込めること（`WRITABLE`）である。
`map_to` は、途中のページテーブルを新しく作るためにフレームアロケータも受け取る。
`map_to` が `unsafe` なのは、誤ったマッピング（すでに使われているフレームへのマップなど）がメモリ安全性を壊しうるからで、ここでは未使用のフレームを未使用のページに対応づけるだけなので安全に使える。
返ってきた `MapperFlush` の `flush` を呼んで、そのページの古い変換結果を **TLB**（アドレス変換のキャッシュ）から追い出す。

すべてのページをマップし終えたら、最後にその範囲をアロケータに渡す。
`ALLOCATOR` と `init` は次の節で説明する。

## linked_list_allocator を使う

アロケータには、`linked_list_allocator` クレートを使う。
空き領域を連結リストで管理するアロケータで、`no_std` で使える。
仕組みは次の章で同じものを自分で書きながら説明するので、ここでは使い方だけを見る。

Cargo.toml

```toml
linked_list_allocator = "0.10"
```

src/allocator.rs

```rust
/// `alloc` クレート（Box、Vec など）が使うグローバルアロケータ
#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();
```

`LockedHeap` は、アロケータ本体の `Heap` をスピンロックで包んだ型で、`GlobalAlloc` を実装している。
先に見たとおり、`GlobalAlloc` のメソッドは `&self` しか受け取らないので、空き領域の記録を書き換えるためにロックが要る。
`Cargo.lock` には、このロックの実装に使われる `spinning_top` クレートも加わった。

`LockedHeap::empty()` は、管理する領域をまだ持たない空のアロケータを作る。
`static` の初期化に使えるよう `const fn` になっている。
領域は、ページをマップし終えた後に `init_heap` の最後で渡す。

```rust
    unsafe {
        ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
    }
```

`lock` で中の `Heap` を取り出し、`init` に領域の先頭と大きさを渡す。
`init` が `unsafe` なのは、渡した範囲が実際に使えて、ほかの何にも使われていないことを呼び出し側が保証しなければならないからである。
また、二度呼んではいけない。

元記事は `linked_list_allocator` の 0.9 を使っていて、その `init` は先頭アドレスを `usize` で受け取る。
本書が使う 0.10 の `init` は `*mut u8` を受け取るので、`HEAP_START as *mut u8` と変換して渡している。

## カーネルからヒープを使う

`kernel_main` で `init_heap` を呼び、`alloc` の型を使ってみる。
前の章で書いた、ページを VGA テキストバッファのフレームにマップして "New!" と書くデモは外した。

src/main.rs

```rust
extern crate alloc;

use alloc::{boxed::Box, rc::Rc, vec, vec::Vec};
use blog_os::println;
use bootloader::{BootInfo, entry_point};
use core::panic::PanicInfo;

// ...

/// ブートローダから呼ばれるカーネルの本体
fn kernel_main(boot_info: &'static BootInfo) -> ! {
    use blog_os::allocator;
    use blog_os::memory::{self, BootInfoFrameAllocator};
    use x86_64::VirtAddr;

    println!("Hello World{}", "!");
    blog_os::init();

    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    // ヒープに値を置く
    let heap_value = Box::new(41);
    println!("heap_value at {:p}", heap_value);

    // 要素数が変わる配列を作る
    let mut vec = Vec::new();
    for i in 0..500 {
        vec.push(i);
    }
    println!("vec at {:p}", vec.as_ptr());

    // 参照カウント付きのベクタを作る。カウントが 0 になると解放される
    let reference_counted = Rc::new(vec![1, 2, 3]);
    let cloned_reference = reference_counted.clone();
    println!(
        "current reference count is {}",
        Rc::strong_count(&cloned_reference)
    );
    core::mem::drop(reference_counted);
    println!(
        "reference count is {} now",
        Rc::strong_count(&cloned_reference)
    );

    #[cfg(test)]
    test_main();

    println!("It did not crash!");
    blog_os::hlt_loop();
}
```

ヒープの初期化は、割り込みの準備（`blog_os::init`）とページテーブルの準備の後に置く。
`init_heap` が失敗するのはフレームが尽きたときなどで、その場合は続けても意味がないので `expect` でパニックさせる。

その後で、三種類の型を試している。

- `Box::new(41)` で整数をヒープに置き、`{:p}` でそのアドレスを表示する
- `Vec` に 500 個の要素を足す。足していく途中で容量が足りなくなるたびに、大きな領域への割り当て直しが起きる
- `Rc` を複製してから元を `drop` し、参照カウントが 2 から 1 に減ることを見る

`Vec` のアドレスは `vec.as_ptr()` で表示している。
元記事は `vec.as_slice()` を `{:p}` に渡しているが、いまの Rust でそう書くと、スライスへのポインタがアドレスだけでなく長さ（メタデータ）と一緒に `Pointer { addr: 0x444444440800, metadata: 500 }` の形で表示された。
先頭のアドレスだけを出したいので、先頭要素へのポインタを返す `as_ptr` に変えた。

`cargo run` で起動した画面が次のものである。

![ヒープ割り当てを使ったカーネルの画面](images/ch10-heap.png)

```
Hello World!
heap_value at 0x444444440000
vec at 0x444444440800
.current reference count is 2
reference count is 1 now
It did not crash!
```

`Box` の値はヒープの先頭 `0x444444440000` に置かれた。
`Vec` の領域は先頭から 0x800 バイト（2 KiB）の位置にある。
どの位置が選ばれるかは、割り当て直しの途中で解放された領域をアロケータがどう再利用するかによる。
どちらも `HEAP_START` から始まる範囲に収まっているので、ヒープとして決めた領域から割り当てられていることが分かる。

参照カウントは、複製した直後が 2、元を手放した後が 1 になった。
4 行目の先頭の `.` は、タイマー割り込みのハンドラが出す点が、たまたま行頭に入ったものである。

## ヒープ割り当てのテスト

ヒープが動き続けることを確かめる結合テストを `tests/heap_allocation.rs` に足す。
テストのカーネルでも、テストを走らせる前にヒープを初期化しなければならない。
そのため、`kernel_main` と同じく `entry_point!` でブート情報を受け取るエントリポイントを書く。

tests/heap_allocation.rs

```rust
//! ヒープ割り当てが動くことを確かめる

#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(blog_os::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use blog_os::allocator::HEAP_SIZE;
use bootloader::{BootInfo, entry_point};
use core::panic::PanicInfo;

entry_point!(main);

fn main(boot_info: &'static BootInfo) -> ! {
    use blog_os::allocator;
    use blog_os::memory::{self, BootInfoFrameAllocator};
    use x86_64::VirtAddr;

    blog_os::init();
    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };
    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    test_main();
    blog_os::hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    blog_os::test_panic_handler(info)
}
```

`main` の中身は、`println!` が無いことを除けば `kernel_main` の前半と同じである。
パニックしたときはテストの失敗としてシリアルに出し、QEMU を終了する。

テストは三つ書く。

tests/heap_allocation.rs

```rust
/// 割り当てて読み戻せる
#[test_case]
fn simple_allocation() {
    let heap_value_1 = Box::new(41);
    let heap_value_2 = Box::new(13);
    assert_eq!(*heap_value_1, 41);
    assert_eq!(*heap_value_2, 13);
}

/// 大きな割り当てと、伸長のための再割り当て
#[test_case]
fn large_vec() {
    let n = 1000;
    let mut vec = Vec::new();
    for i in 0..n {
        vec.push(i);
    }
    assert_eq!(vec.iter().sum::<u64>(), (n - 1) * n / 2);
}

/// 解放した領域が再利用される（ヒープの大きさを超える回数を割り当てても尽きない）
#[test_case]
fn many_boxes() {
    for i in 0..HEAP_SIZE {
        let x = Box::new(i);
        assert_eq!(*x, i);
    }
}
```

`simple_allocation` は、二つの値を割り当てて、互いに上書きしていないことを確かめる。
`large_vec` は、1000 要素の `Vec` を作って和を確かめる。
`sum::<u64>()` との比較から、`n` と要素の型は `u64` に推論される。
要素を足していく途中で割り当て直しが何度も起き、そのたびに古い領域が解放される。

`many_boxes` は、`Box` を作っては捨てることを `HEAP_SIZE` 回（102400 回）繰り返す。
`usize` を一つ入れた `Box` は 8 バイトなので、解放された領域が再利用されなければ、合計でヒープの大きさの 8 倍を使うことになり、途中で割り当てに失敗する。
最後まで通れば、解放した領域が次の割り当てに使われていることが分かる。

`cargo test` を実行すると、三つとも `[ok]` になった。
既存のテストもすべて通っている。

## 元記事との違い

- `linked_list_allocator` は 0.9 ではなく 0.10 を使う。0.10 の `init` は先頭アドレスを `*mut u8` で受け取るので、`HEAP_START as *mut u8` を渡す
- `Vec` のアドレスは `vec.as_slice()` ではなく `vec.as_ptr()` で表示する。いまの Rust では、スライスへのポインタを `{:p}` で表示すると長さも一緒に出るため

カーネルはこれでヒープを使えるようになったが、割り当ての中身は `linked_list_allocator` 任せである。
次の章では、同じ `GlobalAlloc` を実装するアロケータを三通り自分で書き、それぞれの得失を比べる。
