# アロケータの設計

> 元記事：[Allocator Designs](https://os.phil-opp.com/allocator-designs/)

前の章では、ヒープの領域を用意して、その管理を `linked_list_allocator` クレートに任せた。
この章では、その管理役を自分で書く。
仕組みの違う三つのアロケータ（バンプアロケータ、連結リストアロケータ、固定サイズブロックアロケータ）を順に作り、前の章のテストに一つ足したもので試す。

## アロケータに求められること

アロケータの仕事は、ヒープの中から空いている領域を選んで渡し、返された領域を記録しておくことである。
最低限の条件は正しさで、同じ領域を二つの割り当てに渡したり、求められたアラインメントを守らなかったりしてはいけない。
そのうえで、次のような性質を比べて設計を選ぶ。

- **速さ**：割り当てと解放にかかる時間。カーネルでもアプリケーションでも、割り当ては頻繁に起きる
- **メモリの使い方**：同じヒープから、どれだけ多くの割り当てに応えられるか
- **断片化への強さ**：空き領域の合計は足りているのに、細切れになっていて大きな割り当てに応えられない状態を **外部断片化** と呼ぶ。求められた大きさより大きい領域を渡して、差が無駄になることを **内部断片化** と呼ぶ
- **並行性**：複数の CPU コアから同時に割り当てても性能が落ちにくいか

この本のカーネルは一つのコアでしか動かさないので、並行性はスピンロックで正しさを保つところまでにとどめる。

## バンプアロケータ

最も単純なのが **バンプアロケータ** である。
ヒープの先頭から順に、求められた分だけ切り出していく。
次に割り当てる位置 `next` を一つ持ち、割り当てのたびにそれを後ろへずらす（bump する）。

src/allocator/bump.rs

```rust
use super::{Locked, align_up};
use alloc::alloc::{GlobalAlloc, Layout};
use core::ptr;

/// バンプアロケータ。ヒープを先頭から順に切り出し、すべて解放されたときだけ先頭に戻る
pub struct BumpAllocator {
    heap_start: usize,
    heap_end: usize,
    /// 次に割り当てる位置
    next: usize,
    /// 解放されていない割り当ての数
    allocations: usize,
}
```

切り出した領域は、個別には再利用できない。
`next` より前のどこが解放されたかを覚えていないからである。
その代わり、解放されていない割り当ての数 `allocations` を数えておき、それが 0 になったら、ヒープ全体が空いたとみなして `next` を先頭に戻す。

初期化は二段階に分ける。

src/allocator/bump.rs

```rust
impl BumpAllocator {
    /// 空のアロケータを作る。static の初期化に使えるよう const fn にする
    pub const fn new() -> Self {
        BumpAllocator {
            heap_start: 0,
            heap_end: 0,
            next: 0,
            allocations: 0,
        }
    }

    /// ヒープの範囲を与えて初期化する。
    ///
    /// # Safety
    /// 与えた範囲が未使用で、一度しか呼ばれないこと。
    pub unsafe fn init(&mut self, heap_start: usize, heap_size: usize) {
        self.heap_start = heap_start;
        self.heap_end = heap_start + heap_size;
        self.next = heap_start;
    }
}
```

グローバルアロケータは `static` 変数なので、初期値はコンパイル時に作れなければならない。
そこで、`new` を `const fn` にして空の状態を作り、ヒープのページをマップし終えてから `init` で範囲を渡す。
前の章の `LockedHeap::empty()` と `init` の分担と同じ形である。
`init` が `unsafe` なのは、渡した範囲が本当に使えるかをこの関数では確かめられないからである。

### Locked 型で GlobalAlloc を実装する

`GlobalAlloc` のメソッドは `&self` しか受け取らない。
一方、バンプアロケータは割り当てのたびに `next` と `allocations` を書き換える。
前の章で見たとおり、この食い違いはロックで埋める。
アロケータを `spin::Mutex` で包めば、`&self` からでもロックを取って中身を書き換えられる。

素直に考えると、`spin::Mutex<BumpAllocator>` に `GlobalAlloc` を実装すればよさそうに見える。
しかし、これはコンパイルできない。
Rust には、トレイトの実装は、トレイトか型の少なくとも一方が自分のクレートで定義されていなければならないという規則（**孤児ルール**）がある。
`spin::Mutex` は `spin` クレートの型で、`GlobalAlloc` は `core` のトレイトなので、どちらも自分のクレートのものではない。

そこで、`spin::Mutex` を包んだ自分の型 `Locked` を作り、それに `GlobalAlloc` を実装する。
三つのアロケータで共通に使うので、親のモジュールの `src/allocator.rs` に置く。

src/allocator.rs

```rust
/// spin::Mutex で包んだ型。GlobalAlloc のメソッドは &self しか受け取らないので、
/// 中身を書き換えるにはロックが要る。外部クレートの型に外部のトレイト（GlobalAlloc）を
/// 実装することはできないため、自分の型として包む
pub struct Locked<A> {
    inner: spin::Mutex<A>,
}

impl<A> Locked<A> {
    pub const fn new(inner: A) -> Self {
        Locked {
            inner: spin::Mutex::new(inner),
        }
    }

    pub fn lock(&self) -> spin::MutexGuard<'_, A> {
        self.inner.lock()
    }
}
```

`new` は `static` の初期化に使えるよう `const fn` にしてある。
`spin::Mutex::new` も `const fn` なので、これが書ける。

### アドレスを切り上げる align_up

割り当てる領域の先頭は、`Layout` が求めるアラインメントの倍数でなければならない。
`next` がその倍数でないときは、次の倍数まで切り上げてから切り出す。
この切り上げも親のモジュールに置く。

src/allocator.rs

```rust
/// `addr` を `align` の倍数に切り上げる。`align` は 2 のべき乗でなければならない
fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}
```

`Layout` のアラインメントは必ず 2 のべき乗なので、ビット演算で計算できる。
`align` が 2 のべき乗なら、`align - 1` は下位のビットがすべて 1 のマスクになり、`!(align - 1)` はその下位ビットだけが 0 のマスクになる。
`addr` と `!(align - 1)` の論理積を取ると、`addr` 以下で最大の `align` の倍数（切り捨て）が得られる。
先に `align - 1` を足しておくと、`addr` がすでに倍数ならそのまま、そうでなければ次の倍数になる。
たとえば `align` が 8 のとき、`addr` が 16 なら 23 & !7 で 16、17 なら 24 & !7 で 24 になる。

### 割り当てと解放

これで `GlobalAlloc` を実装できる。

src/allocator/bump.rs

```rust
unsafe impl GlobalAlloc for Locked<BumpAllocator> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut bump = self.lock();

        let alloc_start = align_up(bump.next, layout.align());
        let alloc_end = match alloc_start.checked_add(layout.size()) {
            Some(end) => end,
            None => return ptr::null_mut(),
        };

        if alloc_end > bump.heap_end {
            ptr::null_mut() // メモリが足りない
        } else {
            bump.next = alloc_end;
            bump.allocations += 1;
            alloc_start as *mut u8
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        let mut bump = self.lock();

        bump.allocations -= 1;
        if bump.allocations == 0 {
            bump.next = bump.heap_start;
        }
    }
}
```

`alloc` は、`next` をアラインメントに合わせて切り上げた位置から、求められた大きさの領域を切り出す。
とても大きな `Layout` を渡されると、終わりのアドレスの計算があふれる可能性がある。
そこで `checked_add` を使い、あふれたらヌルポインタを返して割り当ての失敗とする。
終わりがヒープの終わりを超えるときも失敗で、収まるなら `next` を進めて割り当ての数を一つ増やす。

`dealloc` は、どの領域が返されたかを見ずに、割り当ての数を一つ減らすだけである。
0 になったときだけ、`next` を先頭に戻す。

### バンプアロケータに差し替えて試す

グローバルアロケータを差し替えるには、`src/allocator.rs` の `ALLOCATOR` の型を変える。
試すときは次のように書き換えた（最終的なコードではこの章の最後に作るアロケータを使う）。

```rust
use bump::BumpAllocator;

#[global_allocator]
static ALLOCATOR: Locked<BumpAllocator> = Locked::new(BumpAllocator::new());
```

あわせて、子のモジュールを宣言しておく。

src/allocator.rs

```rust
pub mod bump;
pub mod fixed_size_block;
pub mod linked_list;
```

このままビルドすると、`init_heap` の最後の行が型の不一致（mismatched types）でエラーになった。
前の章では `linked_list_allocator` 0.10 の `init` に合わせて先頭アドレスを `*mut u8` で渡していたが、この章で書くアロケータの `init` は `usize` を受け取るからである。
`HEAP_START` をそのまま渡すように戻す。
元記事は `usize` を受け取る 0.9 を前の章から使っているので、この書き換えは要らない。

src/allocator.rs

```rust
    unsafe {
        ALLOCATOR.lock().init(HEAP_START, HEAP_SIZE);
    }
```

試すために、前の章の `tests/heap_allocation.rs` にテストを一つ足す。

tests/heap_allocation.rs

```rust
/// 長く生きる割り当てがあっても、ほかの解放された領域が再利用される
#[test_case]
fn many_boxes_long_lived() {
    let long_lived = Box::new(1); // ずっと解放しない
    for i in 0..HEAP_SIZE {
        let x = Box::new(i);
        assert_eq!(*x, i);
    }
    assert_eq!(*long_lived, 1);
}
```

前の章の `many_boxes` と同じく `Box` を作っては捨てることを `HEAP_SIZE` 回繰り返すが、その間ずっと解放しない `Box` を一つ持っておく。
実際のプログラムでも、長く生きる割り当てと短命な割り当てが混ざるのが普通である。

バンプアロケータで `cargo test --test heap_allocation` を実行すると、テストは三つ目の `many_boxes` まで `[ok]` になり、`many_boxes_long_lived` で失敗した。

```
Error: panicked at .../library/alloc/src/alloc.rs:698:9:
memory allocation of 8 bytes (aligned to 8 bytes) failed
```

QEMU の終了ステータスは 35 だった。
第4章で決めたとおり、QEMU の終了ステータスは書き込んだ値を 1 ビット左にずらして 1 を足したものなので、35 は失敗を表す `0x11` に当たる。

このメッセージは、前の章で見た、割り当て失敗時の既定の処理が出したものである。
失敗した理由は、`long_lived` が解放されないことにある。
`allocations` が一度も 0 に戻らないので `next` は先頭に戻らず、`Box` を作るたびに 8 バイトずつ進んで、100 KiB のヒープを使い切った。
`many_boxes` が通ったのは、各 `Box` を捨てた時点で割り当ての数が 0 に戻り、毎回先頭から使い直せたからである。

### バンプアロケータの得失

バンプアロケータの割り当ては、切り上げと足し算と比較だけで済むので、とても速い。
一方で、割り当てが一つでも残っている限り、解放された領域を再利用できない。
この性質のため、汎用のグローバルアロケータとして使われることはほとんどない。

それでも、まとめて捨ててよい割り当てを集める場面では、この単純さが役に立つ。
一つの処理の間に割り当てたものを処理の終わりにまとめて解放する **アリーナアロケータ** は、バンプアロケータと同じ考え方で作られる。

## 連結リストアロケータ

解放された領域を個別に再利用するには、どこが空いているかを記録しておく必要がある。
ただし、記録のための領域を別に割り当てることはできない。
アロケータ自身がその割り当てを担当しているからである。

**連結リストアロケータ** は、空き領域そのものの中に記録を書き込む。
空き領域の先頭に、その領域の大きさと次の空き領域へのポインタを書いておけば、空き領域が連結リストになる。
空き領域は誰も使っていないので、そこに何を書いてもかまわない。
このリストを **フリーリスト** と呼ぶ。
前の章で使った `linked_list_allocator` クレートも、この方式で作られている。

### リストのノード

src/allocator/linked_list.rs

```rust
use super::{Locked, align_up};
use alloc::alloc::{GlobalAlloc, Layout};
use core::{mem, ptr};

/// 空き領域の先頭に置く、連結リストのノード
struct ListNode {
    size: usize,
    next: Option<&'static mut ListNode>,
}

impl ListNode {
    const fn new(size: usize) -> Self {
        ListNode { size, next: None }
    }

    fn start_addr(&self) -> usize {
        self as *const Self as usize
    }

    fn end_addr(&self) -> usize {
        self.start_addr() + self.size
    }
}
```

`size` は、ノードを含む空き領域全体の大きさである。
`next` は次のノードへの参照で、`&'static mut` にしてある。
ノードはヒープの中にあり、ヒープはカーネルが動いている間ずっと存在するので `'static` で表せる。
`&mut` にしたのは、ノードを指す参照がリストの中に一つしかないことを型で表すためである。
ノード自身のアドレスが空き領域の先頭なので、`start_addr` はノードのアドレスをそのまま返し、`end_addr` はそれに大きさを足す。

### アロケータ本体と空き領域の追加

src/allocator/linked_list.rs

```rust
/// 空き領域を連結リストで管理するアロケータ
pub struct LinkedListAllocator {
    /// 番兵のノード。大きさ 0 で、本物の空き領域は head.next から始まる
    head: ListNode,
}

impl LinkedListAllocator {
    /// 空のアロケータを作る
    pub const fn new() -> Self {
        Self {
            head: ListNode::new(0),
        }
    }

    /// ヒープの範囲を与えて初期化する。
    ///
    /// # Safety
    /// 与えた範囲が未使用で、一度しか呼ばれないこと。
    pub unsafe fn init(&mut self, heap_start: usize, heap_size: usize) {
        unsafe { self.add_free_region(heap_start, heap_size) };
    }

    /// 空き領域をリストの先頭に足す
    unsafe fn add_free_region(&mut self, addr: usize, size: usize) {
        // 空き領域の中にノードを書き込めること
        assert_eq!(align_up(addr, mem::align_of::<ListNode>()), addr);
        assert!(size >= mem::size_of::<ListNode>());

        let mut node = ListNode::new(size);
        node.next = self.head.next.take();
        let node_ptr = addr as *mut ListNode;
        unsafe {
            node_ptr.write(node);
            self.head.next = Some(&mut *node_ptr);
        }
    }
    // ...
}
```

アロケータ本体が持つのは、リストの先頭に置く大きさ 0 の **番兵** のノードだけである。
本物の空き領域は `head.next` からつながる。
番兵を置くと、「先頭のノードを外す」場合と「途中のノードを外す」場合を同じコードで扱える。

`init` は、ヒープ全体を一つの空き領域としてリストに足す。
`add_free_region` は、渡された領域の先頭にノードを書き込み、リストの先頭につなぐ。
ノードを書き込める条件（先頭がノードのアラインメントを満たし、大きさがノード以上であること）は `assert` で確かめる。

`init` と `add_free_region` の中では、`unsafe fn` の中なのに改めて `unsafe {}` を書いている。
第9章で見たとおり、edition 2024 では `unsafe fn` の本体でも unsafe な操作を `unsafe {}` で囲む（囲まないと `unsafe_op_in_unsafe_fn` で警告になる）。
`GlobalAlloc` の `alloc` や `dealloc` も `unsafe fn` なので、その中の unsafe な操作も同じく囲んでいる。
元記事のコードもおおむね同じように囲んでいる。
ただし元記事は、固定サイズブロックアロケータの説明で「`unsafe fn` の本体全体が unsafe ブロックとして扱われる」と書いている。これは edition 2024 より前の扱いで、いまは囲む必要がある。

### 合う空き領域を探す

割り当てでは、リストを先頭からたどり、求められた大きさとアラインメントで切り出せる最初の領域を使う。
この選び方を **ファーストフィット** と呼ぶ。

src/allocator/linked_list.rs

```rust
    /// 大きさと配置が合う空き領域を探し、リストから外して返す
    fn find_region(&mut self, size: usize, align: usize) -> Option<(&'static mut ListNode, usize)> {
        let mut current = &mut self.head;
        while let Some(ref mut region) = current.next {
            if let Ok(alloc_start) = Self::alloc_from_region(region, size, align) {
                // 見つけた領域をリストから外す
                let next = region.next.take();
                let ret = Some((current.next.take().unwrap(), alloc_start));
                current.next = next;
                return ret;
            } else {
                current = current.next.as_mut().unwrap();
            }
        }

        None
    }
```

`current` は、いま見ている領域 `region` の一つ前のノードを指す。
一つ前を持っておくのは、`region` をリストから外すときに、前のノードの `next` を書き換える必要があるからである。

`region` から割り当てられるなら、`region` の次のノードを取り出しておき、`current.next` から `region` 自体を取り出して、`current.next` を `region` の次につなぎ直す。
取り出した `region` と割り当ての開始アドレスを組にして返す。
割り当てられないなら、`current` を次のノードに進める。
最後までたどっても見つからなければ `None` を返す。

領域から切り出せるかどうかは、`alloc_from_region` が判断する。

src/allocator/linked_list.rs

```rust
    /// 領域から割り当てられるなら、割り当ての開始アドレスを返す
    fn alloc_from_region(region: &ListNode, size: usize, align: usize) -> Result<usize, ()> {
        let alloc_start = align_up(region.start_addr(), align);
        let alloc_end = alloc_start.checked_add(size).ok_or(())?;

        if alloc_end > region.end_addr() {
            return Err(()); // 小さすぎる
        }

        let excess_size = region.end_addr() - alloc_end;
        if excess_size > 0 && excess_size < mem::size_of::<ListNode>() {
            // 残りがノードを置けないほど小さいと、空き領域として管理できない
            return Err(());
        }

        Ok(alloc_start)
    }
```

前半はバンプアロケータの `alloc` と同じで、領域の先頭をアラインメントに合わせて切り上げ、終わりが領域に収まるかを見る。
後半では、割り当てた後に残る部分の大きさを確かめる。
残りは空き領域としてリストに戻すので、ノードを書き込めるだけの大きさが要る。
残りが 0 なら戻すものが無いのでよいが、0 より大きくノードより小さいときは、その領域は使わない。

### ノードを書ける大きさに調整する

解放された領域にはノードを書き込むので、どの割り当ても、ノードを置ける大きさとアラインメントを持っていなければならない。
割り当てる前に `Layout` を調整する。

src/allocator/linked_list.rs

```rust
    /// 割り当てる領域にあとでノードを書けるよう、大きさと配置を調整する
    fn size_align(layout: Layout) -> (usize, usize) {
        let layout = layout
            .align_to(mem::align_of::<ListNode>())
            .expect("adjusting alignment failed")
            .pad_to_align();
        let size = layout.size().max(mem::size_of::<ListNode>());
        (size, layout.align())
    }
```

`align_to` は、アラインメントを少なくとも `ListNode` のアラインメントまで引き上げる。
`pad_to_align` は、大きさをアラインメントの倍数まで切り上げる。
こうしておくと、割り当てた領域のすぐ後ろもノードのアラインメントを満たすので、残りを空き領域にしたときにノードを書ける。
最後に、大きさを `ListNode` の大きさ以上にする。

### 割り当てと解放

src/allocator/linked_list.rs

```rust
unsafe impl GlobalAlloc for Locked<LinkedListAllocator> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let (size, align) = LinkedListAllocator::size_align(layout);
        let mut allocator = self.lock();

        if let Some((region, alloc_start)) = allocator.find_region(size, align) {
            let alloc_end = alloc_start.checked_add(size).expect("overflow");
            let excess_size = region.end_addr() - alloc_end;
            if excess_size > 0 {
                // 使わなかった残りは空き領域として戻す
                unsafe { allocator.add_free_region(alloc_end, excess_size) };
            }
            alloc_start as *mut u8
        } else {
            ptr::null_mut()
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let (size, _) = LinkedListAllocator::size_align(layout);

        unsafe { self.lock().add_free_region(ptr as usize, size) }
    }
}
```

`alloc` は、調整した大きさとアラインメントで領域を探し、見つかった領域の後ろに残った部分をリストに戻す。
`dealloc` は、`alloc` と同じ調整をして本当に割り当てた大きさを求め、その領域をリストに足す。
`dealloc` に渡される `Layout` は割り当てたときと同じなので、同じ調整をすれば同じ大きさになる。

`ALLOCATOR` の型を `Locked<LinkedListAllocator>` に替えて `cargo test --test heap_allocation` を実行すると、`many_boxes_long_lived` を含む四つのテストがすべて `[ok]` になった。
解放された `Box` の領域がリストに戻り、次の `Box` に再利用されるからである。

### 結合しないことによる断片化

この実装は、解放した領域を、隣の空き領域とつなげずにリストに足す。
そのため、割り当てと解放を繰り返すと、ヒープが小さな空き領域に細切れになっていく。
たとえば、ヒープ全体を最小の割り当て（`size_align` で切り上げた後の、ノードと同じ 16 バイト）で埋めてから全部解放すると、リストには 16 バイトの空き領域が並ぶだけになる。
空き領域の合計はヒープ全体と同じなのに、32 バイトの割り当てにも応えられない。
これが外部断片化である。

`linked_list_allocator` クレートは、空き領域をアドレス順に並べておき、解放のときに隣り合う空き領域を一つにつなげる（**結合**）ことで、この問題を和らげている。
この本の実装では結合を省いたので、長く動かすと割り当てに失敗しやすくなる可能性がある。

もう一つの弱点は速さである。
割り当てのたびにリストを先頭からたどるので、空き領域が増えるほど割り当てが遅くなる。

## 固定サイズブロックアロケータ

連結リストアロケータが遅いのは、求められた大きさに合う領域を探して歩くからである。
**固定サイズブロックアロケータ** は、割り当ての大きさを決まった数種類（ブロックの大きさ）に切り上げることで、この探索をなくす。
ブロックの大きさごとに別々のフリーリストを持てば、同じリストのブロックはどれも同じ大きさなので、先頭を一つ取り出すだけで割り当てられる。
解放は、ブロックを対応するリストの先頭に戻すだけで済む。

代わりに、内部断片化が起きる。
たとえば 33 バイトの割り当てには 64 バイトのブロックを渡すので、31 バイトが無駄になる。

### ブロックの大きさとノード

src/allocator/fixed_size_block.rs

```rust
use super::Locked;
use alloc::alloc::{GlobalAlloc, Layout};
use core::{
    mem,
    ptr::{self, NonNull},
};

/// ブロックの大きさの一覧。配置もこの大きさに合わせるので、すべて 2 のべき乗にする
const BLOCK_SIZES: &[usize] = &[8, 16, 32, 64, 128, 256, 512, 1024, 2048];

/// 空きブロックの連結リストのノード
struct ListNode {
    next: Option<&'static mut ListNode>,
}
```

ブロックの大きさは 8 バイトから 2048 バイトまでの 2 のべき乗にした。
空きブロックにはノードを書き込むので、最小のブロックはノード以上の大きさでなければならない。
このノードは `next` だけを持つ。
同じリストのブロックはすべて同じ大きさなので、連結リストアロケータのように大きさを記録する必要がない。
`Option<&mut ListNode>` は、`None` をヌルポインタで表せるので、ポインタ一つ分の 8 バイトに収まる。

ブロックの大きさは、ブロックのアラインメントとしても使う。
大きさ `s` のブロックを `s` の倍数のアドレスに置いておけば、大きさとアラインメントがどちらも `s` 以下の割り当てには、そのブロックをそのまま渡せる。
2048 バイトより大きい割り当ては、ブロックでは扱わず、後で述べる別のアロケータに任せる。

### アロケータ本体

src/allocator/fixed_size_block.rs

```rust
/// 大きさごとに空きブロックのリストを持つアロケータ。
/// 一覧より大きい割り当てと、リストが空のときは、連結リストのアロケータに任せる
pub struct FixedSizeBlockAllocator {
    list_heads: [Option<&'static mut ListNode>; BLOCK_SIZES.len()],
    fallback_allocator: linked_list_allocator::Heap,
}
```

`list_heads` は、ブロックの大きさごとのフリーリストの先頭を並べた配列である。
`list_heads[i]` が、大きさ `BLOCK_SIZES[i]` のブロックのリストになる。

`fallback_allocator` は、ブロックで扱えない割り当てを引き受ける **フォールバック** 用のアロケータである。
ここでは、自分で書いた `LinkedListAllocator` ではなく、`linked_list_allocator` クレートの `Heap`（前の章の `LockedHeap` の中身で、ロックを持たないもの）を使う。
結合を実装しているので、大きな割り当てが続いても断片化しにくいからである。
フォールバックが受け持つのは次の二つである。

- 2048 バイトより大きい割り当て
- 対応するリストが空のときに、新しいブロックを作るための割り当て

src/allocator/fixed_size_block.rs

```rust
impl FixedSizeBlockAllocator {
    /// 空のアロケータを作る
    pub const fn new() -> Self {
        // Option<&mut T> は Copy でないので、配列の初期化に定数を使う
        const EMPTY: Option<&'static mut ListNode> = None;
        FixedSizeBlockAllocator {
            list_heads: [EMPTY; BLOCK_SIZES.len()],
            fallback_allocator: linked_list_allocator::Heap::empty(),
        }
    }

    /// ヒープの範囲を与えて初期化する。
    ///
    /// # Safety
    /// 与えた範囲が未使用で、一度しか呼ばれないこと。
    pub unsafe fn init(&mut self, heap_start: usize, heap_size: usize) {
        unsafe {
            self.fallback_allocator
                .init(heap_start as *mut u8, heap_size)
        };
    }

    /// 連結リストのアロケータで割り当てる
    fn fallback_alloc(&mut self, layout: Layout) -> *mut u8 {
        match self.fallback_allocator.allocate_first_fit(layout) {
            Ok(ptr) => ptr.as_ptr(),
            Err(_) => ptr::null_mut(),
        }
    }
}
```

`[None; N]` のような配列の初期化は、要素の型が `Copy` でないと書けない。
`&mut` は `Copy` でないので、`Option<&'static mut ListNode>` も `Copy` ではない。
ただし、繰り返す値が定数であれば `Copy` でなくても許されるので、`None` を定数 `EMPTY` にしてから `[EMPTY; BLOCK_SIZES.len()]` と書く。

`init` は、ヒープ全体をフォールバックのアロケータに渡すだけである。
最初はどのリストも空で、ブロックは割り当てが来たときにフォールバックから切り出して作る。
`Heap::init` は前の章と同じく 0.10 の API なので、先頭アドレスを `*mut u8` に変換して渡す。

`fallback_alloc` は、`Heap::allocate_first_fit` で割り当てる。
これは成功すると `NonNull<u8>` を、失敗すると `Err` を返すので、`GlobalAlloc` の約束に合わせて生のポインタかヌルポインタに直す。

### 使うブロックを選ぶ

src/allocator/fixed_size_block.rs

```rust
/// 割り当てに使うブロックの大きさを選び、その BLOCK_SIZES 上の番号を返す
fn list_index(layout: &Layout) -> Option<usize> {
    let required_block_size = layout.size().max(layout.align());
    BLOCK_SIZES.iter().position(|&s| s >= required_block_size)
}
```

ブロックの大きさはアラインメントも兼ねるので、大きさとアラインメントの大きいほうを満たす最小のブロックを選ぶ。
2048 バイトでも足りなければ `None` を返す。

### 割り当てと解放

src/allocator/fixed_size_block.rs

```rust
unsafe impl GlobalAlloc for Locked<FixedSizeBlockAllocator> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut allocator = self.lock();
        match list_index(&layout) {
            Some(index) => match allocator.list_heads[index].take() {
                Some(node) => {
                    // リストの先頭のブロックを渡す
                    allocator.list_heads[index] = node.next.take();
                    node as *mut ListNode as *mut u8
                }
                None => {
                    // リストが空なので、新しいブロックを作る
                    let block_size = BLOCK_SIZES[index];
                    let block_align = block_size;
                    let layout = Layout::from_size_align(block_size, block_align).unwrap();
                    allocator.fallback_alloc(layout)
                }
            },
            None => allocator.fallback_alloc(layout),
        }
    }
    // ...
}
```

`alloc` は、まず使うリストを選ぶ。
リストにブロックがあれば、先頭のノードを外してそのアドレスを返す。
リストが空なら、ブロックの大きさとアラインメントでフォールバックから新しいブロックを割り当てる。
求められた大きさではなくブロックの大きさで割り当てるのは、解放されたときにこのブロックをリストに戻し、同じ大きさの別の割り当てに使い回すためである。
どのブロックにも収まらない割り当ては、フォールバックにそのまま渡す。

src/allocator/fixed_size_block.rs

```rust
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let mut allocator = self.lock();
        match list_index(&layout) {
            Some(index) => {
                // 解放されたブロックをリストの先頭に戻す
                let new_node = ListNode {
                    next: allocator.list_heads[index].take(),
                };
                // ブロックの中にノードを書けること
                assert!(mem::size_of::<ListNode>() <= BLOCK_SIZES[index]);
                assert!(mem::align_of::<ListNode>() <= BLOCK_SIZES[index]);
                let new_node_ptr = ptr as *mut ListNode;
                unsafe {
                    new_node_ptr.write(new_node);
                    allocator.list_heads[index] = Some(&mut *new_node_ptr);
                }
            }
            None => {
                let ptr = NonNull::new(ptr).unwrap();
                unsafe { allocator.fallback_allocator.deallocate(ptr, layout) };
            }
        }
    }
```

`dealloc` は、割り当てのときと同じ `list_index` で、その領域がどのリストのブロックかを求める。
`Layout` は割り当てのときと同じなので、同じリストが選ばれる。
ブロックなら、その中にノードを書き込んでリストの先頭につなぐ。
二つの `assert` は、ノードがブロックに収まることを確かめている。
ブロックでない割り当ては、フォールバックの `deallocate` に返す。

一度ブロックとして切り出された領域は、解放されてもフォールバックには戻らず、同じ大きさのリストに残り続ける。
16 バイトの割り当てを大量にして全部解放した後で、その領域を 32 バイトの割り当てに使うことはできない。
この本の用途ではこれで足りるが、割り当ての大きさの傾向が途中で大きく変わるプログラムでは、ヒープを無駄にする可能性がある。

### 最終的なグローバルアロケータ

最終的なコードでは、この固定サイズブロックアロケータをグローバルアロケータにする。

src/allocator.rs

```rust
use fixed_size_block::FixedSizeBlockAllocator;
// ...

/// `alloc` クレート（Box、Vec など）が使うグローバルアロケータ
#[global_allocator]
static ALLOCATOR: Locked<FixedSizeBlockAllocator> = Locked::new(FixedSizeBlockAllocator::new());
```

`cargo test --test heap_allocation` では、四つのテストがすべて `[ok]` になった。
`cargo test` で実行するほかのテストもすべて通っている。

### 固定サイズブロックアロケータの変種

元記事は、固定サイズブロックアロケータの変種で、Linux などのカーネルでも使われているものとして、次の二つを短く紹介している。

- **スラブアロケータ**：ブロックの大きさを、カーネルの中で選んだ型の大きさにそのまま合わせる。その型の割り当てはブロックにちょうど収まるので、メモリが無駄にならない。ほかのアロケータと組み合わせて使うことが多く、たとえば固定サイズブロックアロケータが渡したブロックをさらに細かく分けるのに使える
- **バディアロケータ**：空きブロックを連結リストではなく二分木で管理し、ブロックの大きさを 2 のべき乗に限る。ある大きさのブロックが要るときは、大きいブロックを半分に割って木の二つの子にする。解放したブロックは、木の上で隣にあるブロック（バディ）も空いていれば、つなげて二倍の大きさのブロックに戻す。このつなげ直しで外部断片化が減り、解放された小さいブロックを大きな割り当てに使える。フォールバックのアロケータも要らないので、性能の見積もりも立てやすい。一方で、大きさが 2 のべき乗に限られるので内部断片化で無駄になるメモリが多くなりやすく、スラブアロケータと組み合わせて使うことが多い

## 三つのアロケータを比べる

三つのアロケータを差し替えて `cargo test --test heap_allocation` を実行した結果と、ここまでに見た性質をまとめる。

| | バンプ | 連結リスト | 固定サイズブロック |
|---|---|---|---|
| 割り当ての手間 | 切り上げと足し算だけ | リストを先頭からたどる | リストの先頭を外すだけ（2048 バイト以下） |
| 解放した領域の再利用 | すべて解放されたときだけ | 個別に再利用する | 同じ大きさのリストで再利用する |
| 断片化 | 再利用できないことが問題 | 結合しないので外部断片化しやすい | 内部断片化が起きる |
| `many_boxes_long_lived` | 失敗 | 成功 | 成功 |

割り当ての速さの違いは、元記事も設計から論じているだけで、測ってはいない。
この本でも性能は測っていない。
テストの実行時間はどのアロケータでも約 3 秒（ビルドを含む、debug ビルド）で、この規模では違いが表れなかった。

## 元記事との違い

- 元記事は `linked_list_allocator` 0.9 を使う。本書が使う 0.10 の `Heap::init` は先頭アドレスを `*mut u8` で受け取るので、`FixedSizeBlockAllocator::init` では `heap_start as *mut u8` と変換して渡す

これで、カーネルは自分で書いたアロケータでヒープを管理するようになった。
次の章では、このヒープを使って `Future` をヒープに置き、async/await で複数のタスクを切り替えて動かす。
