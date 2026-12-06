# ハードウェア割り込み

> 元記事：[Hardware Interrupts](https://os.phil-opp.com/hardware-interrupts/)

前の二つの章で扱ったのは、CPU 自身が命令を実行する途中で起こす例外だった。
この章では、CPU の外にある装置が CPU に知らせを送る**ハードウェア割り込み**を受け取る。
対象はタイマーとキーボードの二つで、章の終わりには、キーボードで打った文字がカーネルの画面に出るようになる。

## 割り込みで装置の知らせを受け取る

装置の状態を知る方法は大きく二つある。
一つは、カーネルが装置に「何か起きたか」を繰り返し問い合わせる**ポーリング**である。
もう一つは、何か起きたときに装置のほうから CPU に知らせる**割り込み**である。

ポーリングは仕組みが単純な代わりに、何も起きていない間も問い合わせに CPU の時間を使う。
問い合わせの間隔を広げれば CPU の時間は浮くが、今度はキーを押してから反応するまでが遅れる。
割り込みなら、キーが押されたときだけ CPU が呼び出されるので、この二つを両立できる。

CPU 例外のときと同じく、割り込みが来ると CPU はいまの処理を中断し、割り込み記述子表（IDT）に登録したハンドラを呼ぶ。
ハンドラが戻れば、中断した処理が続きから再開する。
例外との違いは、割り込みがいつ来るかを実行中のコードが決められない点にある。
カーネルのどの命令の直後にもハンドラが割り込みうるので、この章の後半ではそれが原因の不具合を二つ直す。

## 8259 PIC

装置をすべて CPU に直接つなぐと、CPU の側に装置の数だけ入力が要る。
そこで PC では、装置と CPU の間に**割り込みコントローラ**を置き、装置からの割り込みをまとめて CPU に渡す。

x86 の PC で長く使われてきたのが Intel の **8259 PIC**（Programmable Interrupt Controller）である。
いまの PC は後継の APIC を使っているが、互換のために 8259 PIC のインターフェースも残しており、QEMU もこれをまねている。
APIC のほうが機能は多いものの設定が込み入っているので、この章では 8259 PIC を使う。

8259 PIC 一つが受け付ける入力（割り込み線）は 8 本である。
PC ではこれを二つつなげて使い、二つめ（**従 PIC**）の出力を一つめ（**主 PIC**）の入力の一本につないでいる。
主な割り当ては次のとおりである。

| PIC | 線 | つながっている装置 |
| --- | --- | --- |
| 主 | 0 | タイマー |
| 主 | 1 | キーボード |
| 主 | 2 | 従 PIC |
| 主 | 3〜7 | シリアルポート、プリンタ、フロッピーディスクなど |
| 従 | 0〜7 | リアルタイムクロック、マウス、ハードディスクなど |

PIC は、割り込みが来た線に応じて、CPU に割り込みの番号を渡す。
主 PIC の線 0 を何番として渡すか（**オフセット**）は設定で決められる。
BIOS は主 PIC のオフセットを 8 番にしていることが多く、この場合タイマーの割り込みは 8 番（ダブルフォールトと同じ番号）で届く[^bios-offset]。
CPU 例外は 0〜31 番を使うので、このままではハードウェア割り込みを CPU 例外と区別できない。
そこで、例外の次の 32 番から主 PIC の 8 個を、続く 40 番から従 PIC の 8 個を並べる。

PIC が割り込みを一つ CPU に渡すと、ハンドラが処理を終えたことを知らせるまで、PIC は次の割り込みを渡さない。
この終わりの知らせを **EOI**（End of Interrupt）という。
EOI はハンドラの最後で送る必要があり、これを忘れたときの症状は後で見る。

## 依存クレートを足す

PIC の設定は、決まった I/O ポートに決まった順で値を書き込んで行う。
その手順は `pic8259` クレートにまとまっているので、これを使う。
キーボードの入力を文字に変える `pc-keyboard` クレートも、ここで一緒に足しておく。

Cargo.toml

```toml
[dependencies]
bootloader = "0.9"
volatile = "0.2.6"
spin = "0.9"
x86_64 = "0.15"
uart_16550 = "0.3"
pic8259 = "0.11"
pc-keyboard = "0.8"
lazy_static = { version = "1.5", features = ["spin_no_std"] }
```

## PIC を初期化する

`pic8259` の `ChainedPics` は、主従につないだ二つの PIC をまとめて扱う型である。
これを、上で決めたオフセットで作り、`spin::Mutex` に入れて static に置く。

src/interrupts.rs

```rust
use crate::gdt;
use crate::{print, println};
use lazy_static::lazy_static;
use pic8259::ChainedPics;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

/// 主 PIC の割り込みを IDT の 32 番から始める。0〜31 は CPU 例外が使っている
pub const PIC_1_OFFSET: u8 = 32;
/// 従 PIC はその次の 8 個（40〜47 番）
pub const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;

/// 主従 2 つの 8259 PIC
pub static PICS: spin::Mutex<ChainedPics> =
    spin::Mutex::new(unsafe { ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET) });
```

`use` に `print` を足したのは、この後のタイマーのハンドラで使うためである。

`ChainedPics::new` が unsafe なのは、オフセットを誤ると、PIC の割り込みが CPU 例外の番号と重なってしまうからである。
そうなると、例えばタイマーの割り込みがページフォルトのハンドラを呼ぶ、といったことが起こる。
`ChainedPics::new` は const fn なので、`lazy_static!` を使わずに static の初期化式に書ける。

初期化そのものは、カーネルの初期化関数 `init` に足す。

src/lib.rs

```rust
/// カーネルの初期化。GDT と IDT を読み込み、PIC を初期化して割り込みを有効にする
pub fn init() {
    gdt::init();
    interrupts::init_idt();
    unsafe { interrupts::PICS.lock().initialize() };
    x86_64::instructions::interrupts::enable();
}
```

`initialize` は、二つの PIC にオフセットなどの設定を書き込む。
設定を誤った PIC は予期しない割り込みを送りうるので、これも unsafe である。

最後の `interrupts::enable` は、CPU が外部からの割り込みを受け付けるようにする `sti` 命令を実行する。
ここまでは CPU が割り込みを受け付けない状態だったので、PIC を初期化しても何も起こらなかった。
`sti` を実行した時点から、PIC が渡す割り込みが CPU に届き始める。

元記事によれば、ここで一度実行すると、ダブルフォールトになる。
タイマーは最初から動いていて、IDT の 32 番にハンドラが無いからである[^df]。
次の節でそのハンドラを登録する。

[^df]: 本書ではこの途中の状態を実行して確かめてはいない。ハンドラの無い割り込みが来たときに何が起きるかは、第6章のダブルフォールトの説明と同じ筋で考えられる。

## タイマー割り込みを受け取る

### 割り込みの番号に名前を付ける

IDT に登録するときも EOI を送るときも、割り込みの番号が要る。
数字を直接書く代わりに、番号に名前を付けた列挙型を用意する。

src/interrupts.rs

```rust
/// ハードウェア割り込みの IDT 上の番号
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum InterruptIndex {
    Timer = PIC_1_OFFSET,
    Keyboard,
}

impl InterruptIndex {
    fn as_u8(self) -> u8 {
        self as u8
    }
}
```

`#[repr(u8)]` で各値を `u8` として表すように指定し、最初の `Timer` を 32 番（主 PIC の線 0）にする。
値を書いていない `Keyboard` は、直前の値に 1 を足した 33 番（主 PIC の線 1）になる。
`as_u8` は、`as` による変換を毎回書かずに済ませるための小さな関数である。

### IDT に登録する

CPU 例外のハンドラは、`idt.breakpoint` のように名前の付いたフィールドに登録した。
32 番以降には名前が無いので、添字で指定する。

src/interrupts.rs

```rust
lazy_static! {
    /// 割り込み記述子表（IDT）。CPU はここから例外ごとのハンドラを探す。
    /// CPU が使い続けるので 'static でなければならない。
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        idt.breakpoint.set_handler_fn(breakpoint_handler);
        unsafe {
            // ダブルフォールトのときは、壊れているかもしれない今のスタックではなく
            // IST に用意した別のスタックに切り替えてからハンドラを呼ぶ
            idt.double_fault
                .set_handler_fn(double_fault_handler)
                .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
        }
        idt[InterruptIndex::Timer.as_u8()].set_handler_fn(timer_interrupt_handler);
        idt[InterruptIndex::Keyboard.as_u8()].set_handler_fn(keyboard_interrupt_handler);
        idt
    };
}
```

x86_64 クレート 0.15 の `InterruptDescriptorTable` は、添字に `usize` ではなく `u8` をとる。
IDT のエントリはちょうど 256 個なので、`u8` なら範囲外の添字を型の段階で書けなくなる。
そのため、`as_u8` の値をそのまま添字に使える。

### ハンドラを書く

タイマーのハンドラは、まずは割り込みが来たことが分かるように点を一つ打つだけにする。

src/interrupts.rs

```rust
/// タイマー割り込み。いまは点を打つだけ
extern "x86-interrupt" fn timer_interrupt_handler(_stack_frame: InterruptStackFrame) {
    print!(".");

    // 割り込みの処理が終わったことを PIC に伝える（EOI）。伝えないと次の割り込みが来ない
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Timer.as_u8());
    }
}
```

最後の `notify_end_of_interrupt` が EOI を送る。
EOI を送らないと、PIC はタイマーの割り込みがまだ処理中だと見なし、次の割り込みを渡さない。
点は一つだけ打たれて、それきりになる。

`notify_end_of_interrupt` には割り込みの番号を渡す。
`ChainedPics` はこの番号から、割り込みが主従どちらの PIC から来たのかを判断し、従 PIC から来たときは両方に EOI を送る。
誤った番号を渡すと、まだ処理していない割り込みを終わったことにしてしまい、取りこぼす可能性があるので、この関数も unsafe である。

これで実行すると、"It did not crash!" の下に点が一定の間隔で並んでいく（画面はキーボードの節でまとめて示す）。
点の間隔は、PIC とは別の **PIT**（Programmable Interval Timer）というタイマーの設定で決まる。
この章では PIT の設定は変えず、初期値のまま使う。

## 割り込みとロックによるデッドロック

タイマーの割り込みは、カーネルのどの命令の直後にも来うる。
メインの処理が `println!` で画面に書いている最中も例外ではない。

`println!` は、画面に書くために `WRITER` のスピンロックを取る。
ロックを持っている間にタイマーの割り込みが来ると、ハンドラの `print!` も同じ `WRITER` のロックを取ろうとする。
ロックを持っているのは中断されたメインの処理なので、ハンドラはロックが空くのを待ち続ける。
一方、メインの処理はハンドラが戻るまで再開できない。
こうして、どちらも先に進めなくなる**デッドロック**が起きる。

これは、割り込みのある環境でロックを使うと一般に起こりうる問題である。
回避策は、ロックを持っている間は割り込みを止めておくことだ。
x86_64 クレートの `without_interrupts` は、渡したクロージャを割り込みを止めて実行し、終わったら元の状態に戻す。

src/vga_buffer.rs

```rust
#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    use x86_64::instructions::interrupts;

    // WRITER のロックを持っている間に割り込みハンドラが print! するとデッドロックするので、
    // ロックを持つ間は割り込みを止める
    interrupts::without_interrupts(|| {
        WRITER.lock().write_fmt(args).expect("VGA への書き込みに失敗");
    });
}
```

シリアルポートへの出力も、`SERIAL1` のロックについて同じ問題を抱えている。
いまはハンドラからシリアルに書いていないが、将来書いたときに同じ罠にはまらないよう、こちらも直しておく。

src/serial.rs

```rust
#[doc(hidden)]
pub fn _print(args: ::core::fmt::Arguments) {
    use core::fmt::Write;
    use x86_64::instructions::interrupts;

    interrupts::without_interrupts(|| {
        SERIAL1
            .lock()
            .write_fmt(args)
            .expect("シリアルへの書き込みに失敗");
    });
}
```

割り込みを止めている間に来た割り込みは捨てられるわけではなく、PIC の側で待たされ、割り込みを再び受け付けた時点で届く。
ただし、止めている時間が長いと割り込みへの反応がその分遅れるので、止めるのはロックを持つ短い間だけにする。

## テストに入り込むタイマーの点

割り込みが入り込むと、テストも一つ壊れうる。
第3章で書いた `test_println_output` は、`println!` で文字列を書いてから、画面のバッファを読み戻して比べる。
書いてから読み戻すまでの間にタイマーの割り込みが来ると、ハンドラの点が画面に書かれる。
点がちょうど比べている行に入ったり、点で行が埋まって改行が起き、行がずれたりすると、テストは失敗する。
いつ失敗するかは割り込みのタイミングしだいなので、失敗したりしなかったりする。

そこで、書いてから読み戻し終わるまで、割り込みを止めたまま `WRITER` のロックを持ち続けるように書き換える。

src/vga_buffer.rs

```rust
#[test_case]
fn test_println_output() {
    use core::fmt::Write;
    use x86_64::instructions::interrupts;

    let s = "Some test string that fits on a single line";
    // 書いてから読み戻すまでの間にタイマー割り込みが点を打たないよう、
    // 割り込みを止めたまま WRITER のロックを持ち続ける
    interrupts::without_interrupts(|| {
        let mut writer = WRITER.lock();
        writeln!(writer, "\n{}", s).expect("writeln failed");
        for (i, c) in s.chars().enumerate() {
            // 最後に改行したので、書いた文字列は下から 2 行目にある
            let screen_char = writer.buffer.chars[BUFFER_HEIGHT - 2][i].read();
            assert_eq!(char::from(screen_char.ascii_character), c);
        }
    });
}
```

`println!` は内部で `WRITER` のロックを取るので、ロックを持ったままでは使えない。
代わりに、手元のロックに対して `writeln!` で書く。

書く文字列の先頭に `\n` を付けたのは、テストが始まる前にタイマーが点を打っているかもしれないからである。
点が書かれた行に続けて書くと、文字列が行の途中から始まり、列の位置が比べる位置とずれる。
先に改行しておけば、文字列は必ず新しい行の先頭から書かれる。

## hlt で CPU を休ませる

ここまで、カーネルの処理が終わった後や、パニックした後は `loop {}` で回り続けていた。
この空ループは何もしないのに CPU を使い続けるので、CPU 使用率が 100% になる。
割り込みを受け取れるようになったいまは、もっとよい止まり方がある。

x86 の **hlt** 命令は、次の割り込みが来るまで CPU を止める。
割り込みが来ればハンドラが実行され、ハンドラから戻ると hlt の次の命令に進む。
hlt をループで繰り返せば、割り込みのたびに目を覚まし、ハンドラを実行して、また眠る、という動きになる。

src/lib.rs

```rust
/// 次の割り込みが来るまで CPU を止める（hlt）ことを繰り返す。空ループで CPU を回し続けない
pub fn hlt_loop() -> ! {
    loop {
        x86_64::instructions::hlt();
    }
}
```

これを、`src/` の中で `loop {}` を使っていた場所で使う。
`tests/` の統合テストの `loop {}` は、`exit_qemu` の後で戻らないことを示すためだけのものなので、そのままにしている。

src/main.rs

```rust
/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");

    blog_os::init();

    println!("It did not crash!");

    #[cfg(test)]
    test_main();

    blog_os::hlt_loop();
}

/// パニックしたときに呼ばれる。メッセージを画面に出して止まる。
#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("{}", info);
    blog_os::hlt_loop();
}
```

src/lib.rs

```rust
pub fn test_panic_handler(info: &PanicInfo) -> ! {
    // ...
    exit_qemu(QemuExitCode::Failed);
    hlt_loop();
}

// ...

/// `cargo test --lib` のエントリポイント
#[cfg(test)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    init();
    test_main();
    hlt_loop();
}
```

## キーボードの入力を読む

### スキャンコード

キーボードは主 PIC の線 1 につながっているので、その割り込みは 33 番（`InterruptIndex::Keyboard`）として届く。
ハンドラの登録は、タイマーと一緒にすでに済ませてある。

キーが押されたり離されたりすると、キーボードのコントローラは**スキャンコード**と呼ぶ値を用意して割り込みを送る。
スキャンコードは「どのキーが押された（離された）か」を表す番号であり、文字そのものではない。
例えば A のキーを押しても、届くのは「A の位置のキーが押された」という番号で、それが小文字の a なのか大文字の A なのかは、Shift の状態を見てカーネルが決める。

スキャンコードは、PS/2 キーボードのコントローラのデータポート（I/O ポート `0x60`）から読む。
元記事によれば、コントローラは、いまのスキャンコードが読まれるまで次のキーボード割り込みを送らない。
したがって、ハンドラで毎回このポートを読む必要がある。

スキャンコードの割り当て方（**スキャンコードセット**）には複数の版がある。
QEMU のキーボードは、IBM XT 由来の**スキャンコードセット 1** で値を渡してくる。
このセットでは、キーを押したときと離したときで別の値になる（離したときは押したときの値に `0x80` を足した値）。
また、一部のキーは複数バイトの並びで表される。

### pc-keyboard でスキャンコードを文字にする

スキャンコードを文字に変える表を自分で書くこともできるが、複数バイトのキーや Shift の状態まで扱うと手間が大きい。
`pc-keyboard` クレートがこれを引き受けてくれる。

src/interrupts.rs

```rust
/// キーボード割り込み。スキャンコードを読んで文字に変換し、画面に出す
extern "x86-interrupt" fn keyboard_interrupt_handler(_stack_frame: InterruptStackFrame) {
    use pc_keyboard::{DecodedKey, HandleControl, Keyboard, ScancodeSet1, layouts};
    use x86_64::instructions::port::Port;

    lazy_static! {
        // Shift などの状態を割り込みをまたいで覚えておく必要があるので static に置く
        static ref KEYBOARD: spin::Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>> =
            spin::Mutex::new(Keyboard::new(
                ScancodeSet1::new(),
                layouts::Us104Key,
                HandleControl::Ignore,
            ));
    }

    let mut keyboard = KEYBOARD.lock();
    // PS/2 キーボードのコントローラのデータポート
    let mut port = Port::new(0x60);

    let scancode: u8 = unsafe { port.read() };
    if let Ok(Some(key_event)) = keyboard.add_byte(scancode) {
        if let Some(key) = keyboard.process_keyevent(key_event) {
            match key {
                DecodedKey::Unicode(character) => print!("{}", character),
                DecodedKey::RawKey(key) => print!("{:?}", key),
            }
        }
    }

    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Keyboard.as_u8());
    }
}
```

`Keyboard` には三つの指定を渡して作る。

- **`ScancodeSet1`**：スキャンコードセット 1 として読む
- **`layouts::Us104Key`**：US 配列の 104 キーのキーボードとして、キーを文字に対応させる
- **`HandleControl::Ignore`**：Ctrl を押しながら文字のキーを押しても、ふつうの文字として扱う（もう一つの選択肢は、Ctrl+A などを制御文字に変える `MapLettersToUnicode`）

`Keyboard` は、Shift が押されたままかどうかや、複数バイトのキーの途中まで読んだことを覚えている。
この状態は割り込みをまたいで保つ必要があるので、ハンドラの中の `lazy_static!` で static に置き、`Mutex` で包む。
元記事は `lazy_static!` を使わず、ふつうの `static` に置いている。
`Keyboard::new` と `ScancodeSet1::new` が const fn なので、コンパイル時に初期化できるからである。
本書で使う pc-keyboard 0.8 でも、この二つは const fn として定義されている。
この本では、第3章の `WRITER` などとそろえて `lazy_static!` を使った。
元記事の書き方に変えても動くはずだが、筆者は試していない。

ハンドラの処理は二段に分かれている。
`add_byte` はスキャンコードを 1 バイト受け取り、キーの押し下げや離しが一つ分そろったら `KeyEvent` を返す。
複数バイトのキーの途中では `Ok(None)` が返るので、何もしない。
`process_keyevent` は、その `KeyEvent` を Shift などの状態と配列に照らして `DecodedKey` に変える。
文字になるキーは `DecodedKey::Unicode` として返り、Shift や矢印キーのように文字にならないキーは `DecodedKey::RawKey` として返る。
ここでは文字はそのまま、文字にならないキーは `{:?}` で名前を出す。

ポートの読み出しが unsafe なのは、I/O ポートの読み書きが装置の状態を変えうるからである。
最後に、タイマーと同じく EOI を送る。

### 動かして確かめる

QEMU を起動し、QEMU のモニタの `sendkey` コマンドで、`h`、`e`、`l`、`l`、`o`、`spc`、`shift-o`、`shift-s`、`ret` を順に送った。
結果の画面が次である。

![タイマーの点の間にキーボードの入力が表示された画面](images/ch07-keyboard.png)

"Hello World!" と "It did not crash!" の下に、タイマーの点が並び続けている。
その間に、送ったキーが届いた順に表示されている。

- `h`、`e`、`l`、`l`、`o` はそのまま小文字で出ている
- スペースは空白として出ている
- `shift-o` は "LShiftO" と出ている。Shift を押したことが `DecodedKey::RawKey(LShift)` として返り、`{:?}` で "LShift" と表示された後、Shift が効いた状態で O が大文字になった
- `shift-s` も同じく "LShiftS" になっている
- `ret`（Enter）は改行になり、その後の点は次の行に続いている

`cargo test` を実行すると、テストはすべて `[ok]` になった。

## 元記事との違い

- `pc-keyboard` クレートは、元記事の 0.7 ではなく 0.8 を使った。`Keyboard::new` に渡す三つの引数と、`add_byte`、`process_keyevent` の使い方は元記事と同じである
- キーボードの状態を持つ `KEYBOARD` を、元記事はふつうの `static` に置いているが、本書のコードは `lazy_static!` で置いている

これでカーネルは、CPU 例外に加えて、装置からの割り込みにも応えられるようになった。
次の章からはメモリ管理に移り、カーネルが実際に使っているアドレスの仕組みであるページングを見ていく。

[^bios-offset]: 元記事は、初期状態のオフセットを 0〜15 番として説明している。実際の値は BIOS の設定によるので、この本では「多い」と書くにとどめる。いずれにしても、初期化してオフセットを 32 番以降に移す必要がある。
