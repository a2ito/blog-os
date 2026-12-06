# async/await

> 元記事：[Async/Await](https://os.phil-opp.com/async-await/)

ここまでのカーネルは、`kernel_main` という一本の処理の流れしか持っていなかった。
キーボードの入力は割り込みハンドラの中で文字に変えて表示していたが、それ以外の仕事を並べて進める仕組みは無い。
この章では、Rust の async/await を使って複数の **タスク** を切り替えながら動かす仕組みをカーネルに作る。
最後には、キーボードの入力を待つタスクと、別の計算をするタスクを同じエグゼキュータの上で動かす。

## マルチタスクの二つの方式

一つの CPU で複数の仕事を同時に進めているように見せることを **マルチタスク** と呼ぶ。
実際には、仕事を少しずつ切り替えながら進めている。
切り替えの方式には大きく分けて二つある。

**プリエンプティブマルチタスク** では、OS がタスクの都合に関係なく、タイマー割り込みなどを使って強制的にタスクを切り替える。
どこで中断されるか分からないので、OS は切り替えのたびにすべてのレジスタを保存し、タスクごとに別々のスタックを用意する必要がある。
その代わり、一つのタスクが CPU を握り続けても、ほかのタスクが止まることはない。
Linux や Windows のスレッドはこの方式である。

**協調的マルチタスク** では、各タスクが自分で「ここで中断してよい」という地点で CPU を手放す。
中断する地点がタスク自身の決めた場所なので、そこまでに必要なものだけを保存すればよく、スタックも全タスクで一つを共有できる。
一方、CPU を手放さないタスクがあると、ほかのタスクはいつまでも動けない。
すべてのタスクが協力する前提に立つので、互いに信頼できるコード（カーネルの中の処理など）に向く。

Rust の async/await は、協調的マルチタスクを言語の機能として書けるようにしたものである。
`.await` の位置が、タスクが CPU を手放す地点になる。

## Future と poll

async/await の土台は `core::future::Future` トレイトである。
**Future** は、まだ用意できていないかもしれない値を表す。
定義は次のとおりで、メソッドは `poll` 一つしかない（`core` の定義を抜粋する）。

```rust
pub trait Future {
    type Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output>;
}

pub enum Poll<T> {
    Ready(T),
    Pending,
}
```

`poll` を呼ぶと、値が用意できていれば `Poll::Ready` に包んで返し、まだなら `Poll::Pending` を返す。
`Pending` を返された側は、後でもう一度 `poll` を呼ぶ必要がある。

問題は、いつもう一度呼べばよいかである。
`Pending` が返るたびにすぐ呼び直すと、何も進まないのに CPU を使い続けることになる。
そこで `poll` には **`Context`** が渡され、その中に **`Waker`** が入っている。
`Pending` を返す Future は、この `Waker` をどこかに預けておく。
待っていた事柄（キーが押された、など）が起きたら、それに気付いた側が `Waker` の `wake` を呼ぶ。
`wake` が呼ばれたことを合図に、Future を `poll` し直せばよい。

### 値を待つ書き方

Future が返す値を使うには、いくつかの書き方がある。

一つは、`Ready` が返るまで `poll` を繰り返す方法である。
簡単だが、待っている間ずっと CPU を使う。

もう一つは、`map` や `then` のような **コンビネータ** で、「値が用意できたらこうする」を Future の組み合わせとして書く方法である。
これなら CPU を無駄に使わないが、処理が長くなると入れ子が深くなる。
さらに、ある段階の値を後の段階で借用したいときに、ライフタイムの扱いが難しくなる。

async/await は、この二つ目の方法を、普通の逐次的なコードの見た目で書けるようにする。

```rust
async fn async_number() -> u32 {
    42
}

async fn example_task() {
    let number = async_number().await;
    println!("async number: {}", number);
}
```

（この二つの関数は、この章の最後の `src/main.rs` にそのまま入っている。）

`async fn` は、呼んだ時点では本体を実行せず、本体を実行する Future を返す。
`async_number()` の戻り値の型は、実際には `impl Future<Output = u32>` である。
`.await` は、その Future が `Ready` を返すまで待ち、中の値を取り出す。
待つ間、`example_task` の Future も `Pending` を返して CPU を手放す。

### 状態機械への変換

コンパイラは `async fn` の本体を **状態機械** に変換する。
本体の始まりと `.await` の位置のそれぞれが状態になり、`poll` が呼ばれるたびに、いまの状態から次の `.await` まで進む。
`.await` で待つことになったら `Pending` を返し、次の `poll` ではその `.await` から再開する。

再開に必要なものは、状態機械の構造体のフィールドとして保存される。
具体的には、`.await` をまたいで生きているローカル変数と、待っている Future そのものである。
保存されるのはこれらだけなので、プリエンプティブな切り替えのようにすべてのレジスタやスタックを保存する必要がない。
状態機械の大きさはコンパイル時に決まり、タスクごとに必要な分だけのメモリで済む。

### Pin と自己参照

状態機械に保存されるローカル変数の中には、ほかのローカル変数への参照が含まれることがある。
たとえば、配列を作り、その要素への参照を持ったまま `.await` すると、状態機械の構造体は「自分のフィールドを指すポインタ」を自分のフィールドとして持つ。
このような構造体を **自己参照構造体** と呼ぶ。

自己参照構造体をメモリ上で動かす（ムーブする）と、中のポインタは古い場所を指したままになり、壊れる。
そこで Rust では、`poll` が `self: Pin<&mut Self>` を受け取るようにしている。
**`Pin`** に包まれたポインタは、指す先の値が二度と動かないことを約束する。
いったん `poll` を始めた Future は、もう動かせない。

Future を動かないようにする手軽な方法は、ヒープに置いて `Box::pin` で固定することである。
ヒープ上の値は、`Box` 自体をムーブしても、指す先の場所は変わらない。
前の 2 章でカーネルにヒープを用意したので、この方法が使える。

なお、自己参照を持たない型は **`Unpin`** トレイトを実装していて、`Pin` に包んでも普通に動かせる。
`Pin` の制約が効くのは、async ブロックの状態機械のように `Unpin` でない型だけである。

### エグゼキュータ

Future は `poll` されないと進まない。
タスクを持っておき、`poll` を呼んで進める役を **エグゼキュータ** と呼ぶ。
良いエグゼキュータは、`Waker` で起こされたタスクだけを `poll` し、することが無いときは CPU を休ませる。
この章では、まず `Waker` を使わない素朴なエグゼキュータを作り、その後で `Waker` に対応したものに作り替える。

## タスクを表す Task 型

エグゼキュータが扱う単位として `Task` 型を作る。
タスクまわりのコードは `src/task/` に置き、`src/lib.rs` にモジュールを足す。

src/lib.rs

```rust
pub mod serial;
pub mod task;
pub mod vga_buffer;
```

src/task/mod.rs

```rust
use alloc::boxed::Box;
use core::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll},
};

pub mod executor;
pub mod keyboard;
pub mod simple_executor;

/// エグゼキュータが実行する単位。中身は結果を返さない Future
pub struct Task {
    id: TaskId,
    /// Future は自分自身への参照を持ちうるので、ヒープに置いて動かないよう Pin で固定する
    future: Pin<Box<dyn Future<Output = ()>>>,
}

impl Task {
    pub fn new(future: impl Future<Output = ()> + 'static) -> Task {
        Task {
            id: TaskId::new(),
            future: Box::pin(future),
        }
    }

    fn poll(&mut self, context: &mut Context) -> Poll<()> {
        self.future.as_mut().poll(context)
    }
}
```

タスクの Future は `Output = ()` に限った。
タスクは画面に出すなどの副作用のために動かすもので、結果を誰かが受け取ることはないからである。

`future` フィールドの型は `Pin<Box<dyn Future<Output = ()>>>` である。
`dyn Future` にしたのは、`async fn` ごとに違う状態機械の型を、一つのエグゼキュータで同じ `Task` として扱うためである。
`Box` でヒープに置き、`Pin` で動かないことを示す。
`Task::new` の引数に `'static` を付けたのは、タスクがいつまで生きるか分からないので、どこかの借用に依存する Future を受け取らないためである。

`poll` は、`Pin<Box<...>>` から `as_mut` で `Pin<&mut dyn Future>` を取り出して、Future の `poll` を呼ぶ。
エグゼキュータからだけ呼ぶので、公開していない。

src/task/mod.rs

```rust
/// タスクごとに一意な番号
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TaskId(u64);

impl TaskId {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        TaskId(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }
}
```

`TaskId` は、後で作るエグゼキュータがタスクを番号で探すために使う。
`static` の `AtomicU64` を `fetch_add` で一つずつ増やすので、同時に呼ばれても同じ番号は出ない。
番号が重複しないことだけが欲しいので、メモリ順序は最も弱い `Relaxed` で足りる。
`Ord` まで導出しているのは、`BTreeMap` のキーに使うためである。

## 素朴なエグゼキュータ

最初のエグゼキュータは、タスクを待ち行列に並べ、先頭から順に `poll` するだけのものである。

src/task/simple_executor.rs

```rust
use super::Task;
use alloc::collections::VecDeque;
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

/// 最初に作る素朴なエグゼキュータ。待ち状態のタスクも休まず poll し続ける
pub struct SimpleExecutor {
    task_queue: VecDeque<Task>,
}

impl SimpleExecutor {
    pub fn new() -> SimpleExecutor {
        SimpleExecutor {
            task_queue: VecDeque::new(),
        }
    }

    pub fn spawn(&mut self, task: Task) {
        self.task_queue.push_back(task)
    }

    pub fn run(&mut self) {
        while let Some(mut task) = self.task_queue.pop_front() {
            let waker = dummy_waker();
            let mut context = Context::from_waker(&waker);
            match task.poll(&mut context) {
                Poll::Ready(()) => {} // タスクは終わった
                Poll::Pending => self.task_queue.push_back(task),
            }
        }
    }
}
```

`run` は、待ち行列の先頭からタスクを取り出して `poll` する。
`Ready` ならタスクは終わりで、そのまま捨てる。
`Pending` なら、待ち行列の末尾に戻して、後でもう一度 `poll` する。
すべてのタスクが終わると `run` から戻る。

`poll` には `Context` が要り、`Context` は `Waker` から作る。
このエグゼキュータは起こされるのを待たずにすべてのタスクを `poll` し続けるので、`Waker` で起こされても何もしなくてよい。
そこで、何もしない `Waker` を作る。

src/task/simple_executor.rs

```rust
/// 何もしない RawWaker
fn dummy_raw_waker() -> RawWaker {
    fn no_op(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        dummy_raw_waker()
    }

    let vtable = &RawWakerVTable::new(clone, no_op, no_op, no_op);
    RawWaker::new(core::ptr::null(), vtable)
}

/// 起こしても何も起きない Waker
fn dummy_waker() -> Waker {
    unsafe { Waker::from_raw(dummy_raw_waker()) }
}
```

`Waker` は、データへのポインタと、それを操作する関数の表（**vtable**）の組である **`RawWaker`** から作れる。
vtable には、`clone`、`wake`、`wake_by_ref`、`drop` の四つの関数を渡す。
ここでは、データを使わないのでポインタをヌルにし、`clone` は新しい `RawWaker` を作り直し、残りの三つは何もしない関数にした。

元記事では、ヌルポインタを `0 as *const ()` と書いている。
この本では `core::ptr::null()` と書いた。
意味は同じで、整数 0 からポインタを作る書き方に対する clippy の警告（`zero_ptr`）を避けるためである。

`Waker::from_raw` が `unsafe` なのは、vtable の関数が `Waker` の約束（`clone` した `Waker` も同じタスクを起こすことなど）を守っているかをコンパイラが確かめられないからである。
何もしない `Waker` は、この約束を破りようがない。

このエグゼキュータで `example_task` を動かすには、`kernel_main` で次のように書く（最終的なコードには残していない）。

```rust
let mut executor = SimpleExecutor::new();
executor.spawn(Task::new(example_task()));
executor.run();
```

元記事によれば、これで画面に `async number: 42` が出る。
この本では、この段階の画面は撮っていない。
同じ `example_task` を最終的なエグゼキュータで動かした結果は、章の後半で見る。

`SimpleExecutor` は、`Pending` を返したタスクも休まず `poll` し直す。
すぐに終わる `example_task` なら困らないが、キー入力のように長く待つタスクがあると、何も起きていない間も CPU を使い続ける。

## 非同期のキーボード入力

長く待つタスクの例として、キーボードの入力を扱う。
第7章では、キーボード割り込みのハンドラの中で、スキャンコード（キーボードが送ってくるキーの番号）を読んで文字に変換し、画面に出していた。
割り込みハンドラの中で長い処理をすると、その間はほかの割り込みも待たされる。
そこで、ハンドラはスキャンコードを読んでキューに積むだけにし、変換と表示はタスクに任せる。

### 割り込みハンドラから使えるキュー

割り込みハンドラからキューに積む処理には、二つの制約がある。

一つは、ヒープ割り当てをしてはいけないことである。
アロケータは `spin::Mutex` でロックを取って動く。
メインの処理がアロケータのロックを持っている最中にキーボード割り込みが来て、ハンドラの中で割り当てをすると、ハンドラはロックが空くのを待ち続ける。
ロックを持っているメインの処理は、ハンドラが終わるまで再開しないので、デッドロックになる。
同じ理由で、メインの処理が割り込みを有効にしたまま持つことのあるロックを、ハンドラの中で取ることもできない。
画面への出力（`println!`）は、第7章で `without_interrupts` の中でロックを取るようにしたので、ハンドラから使ってもこの問題は起きない。

そこで、**crossbeam-queue** クレートの **`ArrayQueue`** を使う。
`ArrayQueue` は、作るときに容量を決めて領域を一度だけ割り当てる固定長のキューで、その後の `push` と `pop` は割り当てもロックもしない。
アトミックな操作だけで複数の場所から同時に使えるように作られている（このような作りを **ロックフリー** と呼ぶ）。

もう一つの制約は、キューを作る時点である。
`ArrayQueue::new` は領域を割り当てるので、`static` の初期値として書けない。
`lazy_static!` で包むと、最初に触った時点で作られるので、最初のスキャンコードが届いたときに割り込みハンドラの中で割り当てが起きてしまう。
そこで、**conquer-once** クレートの **`OnceCell`** を使い、割り込みハンドラではなくタスクの側から、明示的に一度だけ初期化する。

ほかに、非同期のストリームを表す `Stream` トレイトと、割り込みハンドラから安全に `Waker` を呼べる `AtomicWaker` のために **futures-util** クレートを使う。
三つとも、`no_std` で使うために既定の機能を切り、ヒープを使う機能（`alloc`）だけを有効にする。

Cargo.toml

```toml
crossbeam-queue = { version = "0.3", default-features = false, features = ["alloc"] }
conquer-once = { version = "0.4", default-features = false }
futures-util = { version = "0.3", default-features = false, features = ["alloc"] }
```

### スキャンコードを積む

src/task/keyboard.rs

```rust
use crate::{print, println};
use conquer_once::spin::OnceCell;
use core::{
    pin::Pin,
    task::{Context, Poll},
};
use crossbeam_queue::ArrayQueue;
use futures_util::{
    stream::{Stream, StreamExt},
    task::AtomicWaker,
};
use pc_keyboard::{DecodedKey, HandleControl, Keyboard, ScancodeSet1, layouts};

/// 割り込みハンドラが積み、タスクが取り出すスキャンコードのキュー。
/// 割り込みハンドラの中でヒープ割り当てをしないよう、大きさ固定のキューを最初に一度だけ作る
static SCANCODE_QUEUE: OnceCell<ArrayQueue<u8>> = OnceCell::uninit();
/// キューが空で待っているタスクを起こすための Waker
static WAKER: AtomicWaker = AtomicWaker::new();

/// キーボード割り込みのハンドラから呼ばれる。割り込み中なので、ヒープ割り当てをしない
pub(crate) fn add_scancode(scancode: u8) {
    if let Ok(queue) = SCANCODE_QUEUE.try_get() {
        if queue.push(scancode).is_err() {
            println!("WARNING: scancode queue full; dropping keyboard input");
        } else {
            WAKER.wake();
        }
    } else {
        println!("WARNING: scancode queue uninitialized");
    }
}
```

`SCANCODE_QUEUE` は、まだ中身の無い `OnceCell` として始まる。
`add_scancode` は、`try_get` でキューが初期化済みかを確かめ、初期化済みならスキャンコードを積む。
`try_get` は初期化されていなければ待たずにエラーを返すので、割り込みハンドラの中で呼んでも止まらない。
キューが満杯のときと、まだ初期化されていないときは、入力を捨てて警告を出す。

積めたら、`WAKER.wake()` で待っているタスクを起こす。
**`AtomicWaker`** は `Waker` を一つだけ預かる入れ物で、預けることと起こすことが同時に起きても、ロックを使わずに正しく動く。
タスクが `Waker` を預けていなければ、`wake` は何もしない。

`pub(crate)` にしたのは、この関数を呼ぶのはクレートの中の割り込みハンドラだけで、`main.rs` から呼ばせる理由がないからである。

割り込みハンドラは、スキャンコードを読んで `add_scancode` に渡すだけになる。
第7章で使っていた `pc_keyboard` の `Keyboard` と、それを置いていた `lazy_static!` の `KEYBOARD` は、ハンドラから消える。

src/interrupts.rs

```rust
/// キーボード割り込み。スキャンコードを読んでキューに積むだけにして、変換と表示はタスクに任せる
extern "x86-interrupt" fn keyboard_interrupt_handler(_stack_frame: InterruptStackFrame) {
    use x86_64::instructions::port::Port;

    // PS/2 キーボードのコントローラのデータポート
    let mut port = Port::new(0x60);
    let scancode: u8 = unsafe { port.read() };
    crate::task::keyboard::add_scancode(scancode);

    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Keyboard.as_u8());
    }
}
```

### スキャンコードのストリーム

タスクの側からは、スキャンコードを **ストリーム** として受け取る。
`Future` が値を一つだけ返すのに対し、`Stream` は値を何度も返す。
`Stream` の `poll_next` は、次の値があれば `Ready(Some(値))` を、ストリームが終わったら `Ready(None)` を、まだ次の値が無ければ `Pending` を返す。

src/task/keyboard.rs

```rust
/// スキャンコードを非同期に受け取るストリーム
pub struct ScancodeStream {
    /// モジュールの外から ScancodeStream { } で作れないようにする
    _private: (),
}

impl ScancodeStream {
    pub fn new() -> Self {
        SCANCODE_QUEUE
            .try_init_once(|| ArrayQueue::new(100))
            .expect("ScancodeStream::new should only be called once");
        ScancodeStream { _private: () }
    }
}
```

`ScancodeStream::new` で、容量 100 のキューを作って `SCANCODE_QUEUE` を初期化する。
ここはタスクの中なので、割り当てをしてよい。
`try_init_once` は、すでに初期化されていればエラーを返すので、`new` を二度呼ぶとパニックする。
キューは一つしかないので、ストリームも一つしか作れないようにしている。
外から使わない `_private` フィールドを置いたのは、モジュールの外で `new` を通さずに作られるのを防ぐためである。

src/task/keyboard.rs

```rust
impl Stream for ScancodeStream {
    type Item = u8;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Option<u8>> {
        let queue = SCANCODE_QUEUE
            .try_get()
            .expect("scancode queue not initialized");

        // すでにあれば Waker を登録せずに返す
        if let Some(scancode) = queue.pop() {
            return Poll::Ready(Some(scancode));
        }

        WAKER.register(cx.waker());
        // 登録する前に割り込みが積んだかもしれないので、もう一度見る
        match queue.pop() {
            Some(scancode) => {
                WAKER.take();
                Poll::Ready(Some(scancode))
            }
            None => Poll::Pending,
        }
    }
}
```

`poll_next` は、まずキューから一つ取り出してみる。
取り出せれば、そのまま返す。

キューが空なら、`Context` の `Waker` を `WAKER` に預けて `Pending` を返したい。
ただし、空だと確かめてから `Waker` を預けるまでの間に割り込みが来てスキャンコードが積まれると、そのときの `wake` は預ける前なので空振りする。
そのまま `Pending` を返すと、キューにスキャンコードがあるのに、次の割り込みまでタスクが起こされない。
そこで、預けた後にもう一度キューを見る。
今度は取り出せたなら、預けた `Waker` は要らないので `take` で取り消してから返す。
二度目も空なら、その後に積まれるスキャンコードでは必ず `wake` が呼ばれるので、安心して `Pending` を返せる。

### キーを表示するタスク

ストリームを使って、押されたキーを表示し続けるタスクを書く。

src/task/keyboard.rs

```rust
/// キーが押されるのを待ち、押された文字を画面に出し続けるタスク
pub async fn print_keypresses() {
    let mut scancodes = ScancodeStream::new();
    let mut keyboard = Keyboard::new(
        ScancodeSet1::new(),
        layouts::Us104Key,
        HandleControl::Ignore,
    );

    while let Some(scancode) = scancodes.next().await {
        if let Ok(Some(key_event)) = keyboard.add_byte(scancode) {
            if let Some(key) = keyboard.process_keyevent(key_event) {
                match key {
                    DecodedKey::Unicode(character) => print!("{}", character),
                    DecodedKey::RawKey(key) => print!("{:?}", key),
                }
            }
        }
    }
}
```

`StreamExt::next` は、ストリームの次の値を返す Future を作る。
これを `.await` すると、スキャンコードが届くまでタスクは `Pending` で待つ。
届いたスキャンコードを `pc_keyboard` で文字に変換して表示するところは、第7章の割り込みハンドラと同じである。

第7章では、Shift キーの状態などを割り込みをまたいで覚えておくために、`Keyboard` を `static` に置いてロックで包んでいた。
タスクにしたことで、`Keyboard` はただのローカル変数になった。
`.await` をまたいで生きるので、状態機械のフィールドとして保存され、次の `poll` でもそのまま使える。

## Waker に対応したエグゼキュータ

`print_keypresses` を `SimpleExecutor` で動かすと、キーが押されていない間もタスクを `poll` し続ける。
起こされたタスクだけを `poll` するエグゼキュータに作り替える。

src/task/executor.rs

```rust
use super::{Task, TaskId};
use alloc::{collections::BTreeMap, sync::Arc, task::Wake};
use core::task::{Context, Poll, Waker};
use crossbeam_queue::ArrayQueue;

/// 起こされたタスクだけを poll し、することが無ければ CPU を止めるエグゼキュータ
pub struct Executor {
    tasks: BTreeMap<TaskId, Task>,
    /// 実行できるタスクの番号。Waker からも積むので Arc で共有する
    task_queue: Arc<ArrayQueue<TaskId>>,
    /// タスクごとの Waker。poll のたびに作り直さないよう取っておく
    waker_cache: BTreeMap<TaskId, Waker>,
}
```

`SimpleExecutor` は待ち行列にタスクそのものを入れていたが、ここではタスクを `tasks` に番号で保管し、実行できるタスクの番号だけを `task_queue` に入れる。
`Waker` はタスクの番号を `task_queue` に積むことでタスクを起こす。
`Waker` の `wake` は割り込みハンドラから呼ばれることがあるので、`task_queue` にはここでも `ArrayQueue` を使う。
エグゼキュータとすべての `Waker` が同じキューを指せるよう、`Arc` で共有する。

`waker_cache` は、タスクごとに作った `Waker` を取っておく場所である。
`Waker` を作るには割り当てが要るので、`poll` のたびに作り直さないようにする。

src/task/executor.rs

```rust
impl Executor {
    pub fn new() -> Self {
        Executor {
            tasks: BTreeMap::new(),
            task_queue: Arc::new(ArrayQueue::new(100)),
            waker_cache: BTreeMap::new(),
        }
    }

    pub fn spawn(&mut self, task: Task) {
        let task_id = task.id;
        if self.tasks.insert(task.id, task).is_some() {
            panic!("task with same ID already in tasks");
        }
        self.task_queue.push(task_id).expect("queue full");
    }
    // ...
}
```

`spawn` は、タスクを `tasks` に入れ、その番号を `task_queue` に積む。
新しいタスクは一度も `poll` されていないので、最初から実行できるものとして扱う。
番号が重複していたら、どこかに誤りがあるのでパニックさせる。

### 起こされたタスクを poll する

src/task/executor.rs

```rust
    /// キューにあるタスクをすべて poll する
    fn run_ready_tasks(&mut self) {
        // self を分解して、フィールドごとに別々に借用する
        let Self {
            tasks,
            task_queue,
            waker_cache,
        } = self;

        while let Some(task_id) = task_queue.pop() {
            let task = match tasks.get_mut(&task_id) {
                Some(task) => task,
                None => continue, // もう終わったタスク
            };
            let waker = waker_cache
                .entry(task_id)
                .or_insert_with(|| TaskWaker::new(task_id, task_queue.clone()));
            let mut context = Context::from_waker(waker);
            match task.poll(&mut context) {
                Poll::Ready(()) => {
                    // 終わったタスクとその Waker を片付ける
                    tasks.remove(&task_id);
                    waker_cache.remove(&task_id);
                }
                Poll::Pending => {}
            }
        }
    }
```

`run_ready_tasks` は、`task_queue` から番号を取り出し、そのタスクを `poll` することを、キューが空になるまで繰り返す。
取り出した番号のタスクがもう無いことがある。
終わったタスクの `Waker` がまだどこかに残っていて、後から起こされた場合などである。
そのときは読み飛ばす。

`Waker` は `waker_cache` から取り出し、無ければ作って入れる。
`poll` が `Ready` を返したら、タスクとその `Waker` を両方の `BTreeMap` から取り除く。

冒頭で `self` をフィールドごとの変数に分けているのは、元記事のコードに合わせたものである。
元記事は、`or_insert_with` に渡すクロージャが `self` 全体を借用してしまい、`tasks` の可変の借用とぶつかるのを避けるためだと説明している。
ただ、edition 2021 以降のクロージャはフィールド単位で捕捉するので、いまはこの分解が無くても通る。
筆者が試しに分解を外して `self.tasks` などと書き換えたところ、エラーにならずにビルドできた。

### タスクを起こす TaskWaker

src/task/executor.rs

```rust
/// タスクを起こすと、その番号を実行キューに積む Waker
struct TaskWaker {
    task_id: TaskId,
    task_queue: Arc<ArrayQueue<TaskId>>,
}

impl TaskWaker {
    fn new(task_id: TaskId, task_queue: Arc<ArrayQueue<TaskId>>) -> Waker {
        Waker::from(Arc::new(TaskWaker {
            task_id,
            task_queue,
        }))
    }

    fn wake_task(&self) {
        self.task_queue.push(self.task_id).expect("task_queue full");
    }
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_task();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_task();
    }
}
```

`TaskWaker` は、起こすタスクの番号と、実行キューへの参照を持つ。
起こされたら、番号を実行キューに積む。
次に `run_ready_tasks` が回ったときに、そのタスクが `poll` される。

`SimpleExecutor` では `RawWaker` と vtable を自分で組み立てたが、ここでは `alloc::task::Wake` トレイトを使う。
`Wake` を実装した型を `Arc` に包めば、`Waker::from` で `Waker` に変換できる。
vtable は `alloc` が用意するので、`unsafe` も要らない。
`wake` は `Waker` を消費して起こし、`wake_by_ref` は参照のまま起こす。
どちらも番号を積むだけなので、同じ `wake_task` を呼ぶ。

### することが無いときは眠る

src/task/executor.rs

```rust
    pub fn run(&mut self) -> ! {
        loop {
            self.run_ready_tasks();
            self.sleep_if_idle();
        }
    }

    /// 実行できるタスクが無ければ、次の割り込みまで CPU を止める
    fn sleep_if_idle(&self) {
        use x86_64::instructions::interrupts::{self, enable_and_hlt};

        // 空かどうかを確かめてから hlt するまでの間に割り込みが来てタスクが起こされると、
        // それに気付かず眠ってしまう。割り込みを止めて確かめ、有効化と hlt を一度に行う
        interrupts::disable();
        if self.task_queue.is_empty() {
            enable_and_hlt();
        } else {
            interrupts::enable();
        }
    }
```

`run` は、実行できるタスクを `poll` し、することが無くなったら眠る、を繰り返す。
エグゼキュータがタスクを走らせ続けるので、`run` から戻ることはなく、戻り値の型は `!` である。

`sleep_if_idle` は、実行キューが空なら `hlt` 命令で次の割り込みまで CPU を止める。
タスクを起こすのは割り込み（ここではキーボード割り込み）なので、次に起こされるまでの間 CPU を休ませても取りこぼしはない。

ただし、キューが空だと確かめてから `hlt` するまでの間に割り込みが来ると、問題が起きる。
割り込みハンドラがタスクを起こしてキューに番号を積んでも、こちらはすでに空だと判断しているので、そのまま `hlt` で眠ってしまう。
起こされたタスクは、次の割り込みまで `poll` されない。

これを避けるため、確かめる前に割り込みを止める。
空なら `enable_and_hlt` で、割り込みの有効化と `hlt` をまとめて行う。
x86_64 では、割り込みを有効にする `sti` 命令の効果は次の命令の後から現れるので、`sti` の直後に `hlt` を置けば、その間に割り込みが入ることはない。
空でなければ、割り込みを有効に戻して、ループの先頭でタスクを `poll` する。

### カーネルからエグゼキュータを動かす

`kernel_main` の最後で、エグゼキュータにタスクを二つ渡して動かす。
第10章から置いていたヒープのデモは外した。

src/main.rs

```rust
extern crate alloc;

use blog_os::println;
use blog_os::task::{Task, executor::Executor, keyboard};
use bootloader::{BootInfo, entry_point};
use core::panic::PanicInfo;

// ...

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    #[cfg(test)]
    test_main();

    let mut executor = Executor::new();
    executor.spawn(Task::new(example_task()));
    executor.spawn(Task::new(keyboard::print_keypresses()));
    executor.run();
}

async fn async_number() -> u32 {
    42
}

async fn example_task() {
    let number = async_number().await;
    println!("async number: {}", number);
}
```

`executor.run()` は戻らないので、これまで最後に置いていた `println!("It did not crash!")` と `blog_os::hlt_loop()` は消した。
CPU を休ませる役は、`sleep_if_idle` の `hlt` が引き継ぐ。

`cargo run` で起動し、QEMU のモニタから `sendkey` で a、s、y、n、c、スペース、a、w、a、i、t を順に送った画面が次のものである。

![エグゼキュータの上で動くタスクの画面](images/ch12-async-keyboard.png)

`Hello World!` の次の行に `async number: 42` が出ている。
`example_task` は、最初の `poll` で `async_number` の結果を受け取って表示し、`Ready` を返して終わった。
その行頭の `.` は、タイマー割り込みのハンドラが出す点である。

その下には、タイマーの点の間に、送ったキーの文字が `a`、`s`、`y`、`n`、`c`、空白、`a`、`w`、`a`、`i`、`t` の順に並んでいる。
`print_keypresses` は、キーが押されるたびに起こされて文字を表示し、また次のスキャンコードを待つ。
タイマーの点が等間隔に出続けていることから、タスクを待っている間も割り込みは止まっていないことが分かる。

`cargo test` も、すべてのテストが `[ok]` になった。

### このエグゼキュータの先にあるもの

元記事は、このエグゼキュータを拡張する方向として次の四つを挙げている。

- **スケジューリング**：いまは実行キューに入った順に `poll` する（先入れ先出しで、ラウンドロビンとも呼ばれる）。遅延に敏感なタスクや I/O の多いタスクを優先するほうがよい場合もある
- **タスクの生成**：`spawn` は `&mut self` を取るので、`run` を呼んだ後はタスクを足せない。エグゼキュータとキューを共有する `Spawner` 型を別に作れば、タスクの中から新しいタスクを足せるようになる
- **スレッドの利用**：スレッドを作れるようになれば、エグゼキュータを複数のスレッドで動かせる。長く走るタスクがあっても、ほかのタスクが並行して動けるので待ち時間が減り、複数の CPU コアも使える
- **負荷分散**：スレッドで複数のエグゼキュータを動かすときに、すべてのコアが働くようタスクを配る。よく使われる手法に、手の空いたエグゼキュータがほかのエグゼキュータのタスクを引き取る **ワークスティーリング** がある

## 元記事との違い

- 何もしない `RawWaker` のデータポインタを、`0 as *const ()` ではなく `core::ptr::null()` で作る。意味は同じで、clippy の `zero_ptr` の警告を避けるため
- `conquer-once` は、元記事の 0.2 ではなく 0.4 を使う。この章で使う `OnceCell` の `uninit`、`try_init_once`、`try_get` は、元記事と同じ書き方で使えた

それ以外は元記事のとおりに書いて、いまの nightly でもエラーは出なかった。

## ここまでに作ったもの

これで、この本で作る OS は一通りそろった。
最初の章で標準ライブラリに頼らないバイナリを作るところから始めて、次のものを順に積み上げてきた。

- **土台**：ブートローダから制御を受け取る最小のカーネル、VGA テキストバッファへの `println!`、QEMU の上で走らせるテストの仕組み
- **割り込み**：CPU 例外を受け取る割り込み記述子テーブル、スタックを切り替えてダブルフォールトを受け止める仕組み、PIC を通したタイマーとキーボードの割り込み
- **メモリ管理**：4 レベルのページテーブルの読み書き、物理フレームの割り当て、その上に作ったヒープと、自分で書いた三つのアロケータ
- **マルチタスク**：`Future` を `poll` するエグゼキュータと、割り込みで起こされる非同期のキーボード入力

この先に進むなら、題材はいくらでもある。
プリエンプティブなスレッドを作れば、協調しないタスクがあってもカーネル全体が止まらなくなる。
ユーザーモードとシステムコールを用意し、プロセスごとに別のページテーブルを持たせれば、カーネルとアプリケーションを分けられる。
ほかにも、ディスクやネットワークのドライバ、ファイルシステム、複数の CPU コアの起動が考えられる。
はじめにの脚注に書いたとおり、元記事のリポジトリには第3版に向けた作業用のブランチもあり、起動まわりから作り直す道もある。

どの方向に進むにしても、この本で作ったページテーブル、ヒープ、割り込みハンドラ、エグゼキュータがその足場になる。
