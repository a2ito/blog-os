# テスト

> 元記事：[Testing](https://os.phil-opp.com/testing/)

ここまでで、カーネルは画面に文字を出せるようになった。
この先は割り込みやメモリ管理のように、壊れても画面からは原因が分かりにくい部分を足していく。
その前に、カーネルの上でテストを動かす仕組みを作っておく。

普通の Rust のプログラムなら `cargo test` を打てばテストが走る。
しかし、このカーネルは標準ライブラリを使わず、自作のターゲット向けにビルドしている。
標準のテストの仕組みは標準ライブラリの上に作られているので、そのままでは使えない。
そこで、nightly の機能を使ってテストを集めて実行する部分を自分で書き、テストの結果を QEMU の外に取り出す方法を用意する。

## 標準のテストハーネスが使えない理由

`cargo test` は、`#[test]` を付けた関数を集めて実行するプログラム（**テストハーネス**）を自動で組み立てる。
このハーネスは Rust に付属する `test` クレートで書かれており、`test` クレートは標準ライブラリに依存している。
パニックしたテストを失敗として数えるのにも、スレッドとパニックからの巻き戻しを使う。
`#![no_std]` のカーネルには標準ライブラリもスレッドも無いので、`#[test]` は使えない。

代わりに使うのが、nightly の **custom_test_frameworks** という機能である。
この機能を有効にすると、`#[test_case]` を付けた関数をコンパイラが集め、指定した関数（**テストランナー**）にスライスとして渡してくれる。
テストランナーの中身は自分で書くので、標準ライブラリに頼らずに済む。
ただし、パニックしたテストを捕まえて次のテストに進む、といった仕組みは自分で用意するしかない。
この章では、テストが一つでもパニックしたら全体を失敗として終える、という単純な方針をとる。

## テストランナーを用意する

custom_test_frameworks を使うには、クレートの先頭に三つの属性を書く。
次は `src/main.rs` の先頭である。

`src/main.rs`

```rust
#![no_std] // 標準ライブラリをリンクしない
#![no_main] // Rust の通常のエントリポイント（main）を使わない
#![feature(custom_test_frameworks)]
#![test_runner(blog_os::test_runner)]
#![reexport_test_harness_main = "test_main"]
```

`#![test_runner(...)]` には、テストを受け取る関数を指定する。
ここで指定している `blog_os::test_runner` は、後で作るライブラリ側の関数である。

三つ目の `reexport_test_harness_main` は、`#![no_main]` と組み合わせるための設定である。
コンパイラはテストのとき、テストランナーを呼び出す `main` 関数を生成する。
ところがこのカーネルは `#![no_main]` で `main` を使わず、ブートローダから `_start` が呼ばれる。
生成された関数は誰からも呼ばれないまま終わってしまう。
そこで、生成される関数の名前を `test_main` に変えて、`_start` から自分で呼べるようにする。

`src/main.rs`

```rust
/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");

    #[cfg(test)]
    test_main();

    loop {}
}
```

`test_main` はテストのときにしか生成されないので、呼び出しにも `#[cfg(test)]` を付ける。

テストランナー本体は次のとおりである。

`src/lib.rs`

```rust
/// `#[test_case]` を付けた関数をすべて実行し、QEMU を終了する
pub fn test_runner(tests: &[&dyn Testable]) {
    serial_println!("Running {} tests", tests.len());
    for test in tests {
        test.run();
    }
    exit_qemu(QemuExitCode::Success);
}
```

受け取ったテストを順に実行し、最後まで来たら QEMU を成功として終了する。
出力に使っている `serial_println!` と、終了に使っている `exit_qemu` はこの後の節で作る。
引数の型にある `Testable` も同様に後で作る。
これらはすべて、後で `src/main.rs` から切り出すライブラリ `src/lib.rs` に置く。

## テストが終わったら QEMU を止める

テストランナーがすべてのテストを実行し終えても、カーネルは `_start` の `loop {}` に戻って止まるだけである。
QEMU のウィンドウは開いたままになり、`cargo test` は終わらない。
テストの成否を `cargo test` に伝えるには、カーネルの側から QEMU を終了させ、その終了コードで結果を表す必要がある。

実機の PC を電源ごと落とすには、電源管理の規格（APM や ACPI）に沿った手続きが要る。
QEMU には、もっと簡単な方法として **isa-debug-exit** という仮想デバイスがある。
このデバイスを有効にして決まった I/O ポートに値を書き込むと、QEMU は終了する。

### I/O ポート

x86 の CPU が周辺機器とやりとりする方法は二つある。
一つは、第3章の VGA テキストバッファのように、機器をメモリのアドレスに割り当てて普通の読み書きで操作する **メモリマップド I/O** である。
もう一つは、メモリとは別の番号空間（**I/O ポート**）を使い、専用の `in` 命令と `out` 命令で読み書きする **ポートマップド I/O** である。
isa-debug-exit はポートマップド I/O のデバイスで、QEMU を起動するときに使うポートの番号を指定する。

`in` と `out` は Rust の文法には無いので、本来はインラインアセンブリで書く。
ここでは、x86_64 の命令やデータ構造を Rust から扱えるようにした **x86_64** クレートを使う。
このクレートは次の章以降でも、割り込みやページングのために使い続ける。

`Cargo.toml`

```toml
[dependencies]
bootloader = "0.9"
volatile = "0.2.6"
spin = "0.9"
x86_64 = "0.15"
uart_16550 = "0.3"
lazy_static = { version = "1.5", features = ["spin_no_std"] }
```

`uart_16550` は次の節のシリアルポートで使う。
元記事は `uart_16550` の 0.6 を使っているが、本書では 0.3 を使う。
二つの版は API が異なり、次の節のコードは 0.3 の API で書いている。

### QEMU に渡す引数

isa-debug-exit を使うには、QEMU の起動時に `-device isa-debug-exit,iobase=0xf4,iosize=0x04` を渡す。
`iobase` がデバイスを置くポートの番号、`iosize` がその大きさ（4 バイト）である。
`0xf4` は、PC で普通は何も使っていないポートとして元記事が選んでいる番号である。

`cargo run` で QEMU を起動しているのは、第2章で `.cargo/config.toml` に設定した `bootimage runner` である。
bootimage には、テストのときだけ QEMU に引数を足す設定がある。
`Cargo.toml` の `[package.metadata.bootimage]` に書く。

`Cargo.toml`

```toml
[package.metadata.bootimage]
# テストのときだけ QEMU に渡す引数。終了用のデバイスを足し、シリアルを標準出力につなぎ、画面は出さない
test-args = [
    "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
    "-serial", "stdio",
    "-display", "none",
]
# exit_qemu(QemuExitCode::Success) で終了したときの QEMU の終了コード（(0x10 << 1) | 1）
test-success-exit-code = 33
# 無限ループに陥ったテストを打ち切るまでの秒数
test-timeout = 300
```

`-serial stdio` と `-display none` は次の節で説明する。
`test-success-exit-code` と `test-timeout` は、この節の残りで説明する。

### 終了コードを決める

カーネルからは、ポート `0xf4` に 4 バイトの値を書き込む。

`src/lib.rs`

```rust
/// isa-debug-exit デバイスに書く値。0 と 1 は QEMU 自身の終了コードと紛れるので避ける
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failed = 0x11,
}

/// I/O ポート 0xf4 に書き込んで QEMU を終了させる
pub fn exit_qemu(exit_code: QemuExitCode) {
    use x86_64::instructions::port::Port;

    unsafe {
        let mut port = Port::new(0xf4);
        port.write(exit_code as u32);
    }
}
```

`Port::new` で作ったポートに `write` すると、`out` 命令が実行される。
任意のポートへの書き込みは機器を誤って操作しうるので、`write` は `unsafe` になっている。
`iosize` を 4 バイトにしたので、値は `u32` で書く。

書き込んだ値 `v` に対して、QEMU は `(v << 1) | 1` を終了コードにして終了する。
成功を表す `0x10` なら `(0x10 << 1) | 1 = 33`、失敗を表す `0x11` なら `35` になる。
`0` と `1` を使わないのは、書き込んだ結果が `1` と `3` になり、QEMU が別の理由で終了したときの終了コードと区別しにくくなるからである。

ここで問題になるのは、成功のときの終了コードが `0` にならないことである。
`cargo test` は終了コードが `0` 以外のテストを失敗とみなす。
そのため、`Cargo.toml` の `test-success-exit-code = 33` で、`33` を成功として扱うよう bootimage に伝えている。
bootimage はこの値を見て、`cargo test` には `0` を返す。

`test-timeout` は、テストが終わらないときに QEMU を打ち切るまでの秒数である。
テストが無限ループに入ったり、後の章で扱う例外によってカーネルが再起動を繰り返したりすると、QEMU はいつまでも終わらない。
この設定があれば、300 秒たったところで失敗として扱われる。

## 結果をシリアルポートでホストに送る

QEMU を終了できるようになったが、テストの出力は `println!` で VGA の画面に書いているので、QEMU が終わると見えなくなる。
出力はホストの端末に出てほしい。
そのために、**シリアルポート** を使う。

シリアルポートは、データを 1 ビットずつ順に送る古い通信用の口である。
いまの PC にはほとんど付いていないが、QEMU はまねてくれる。
PC のシリアルポートを動かしている部品は **UART** と呼ばれ、16550 という型番のものと互換になっていることが多い。
`uart_16550` クレートは、この UART を初期化して書き込む処理を用意している。

`src/serial.rs`

```rust
use lazy_static::lazy_static;
use spin::Mutex;
use uart_16550::SerialPort;

lazy_static! {
    /// 最初のシリアルポート（COM1、I/O ポート 0x3F8）
    pub static ref SERIAL1: Mutex<SerialPort> = {
        let mut serial_port = unsafe { SerialPort::new(0x3F8) };
        serial_port.init();
        Mutex::new(serial_port)
    };
}
```

UART もポートマップド I/O のデバイスで、最初のシリアルポート（COM1）は `0x3F8` 番から始まるポートを使う。
`SerialPort::new` が `unsafe` なのは、渡したポート番号の先に本当に UART がつながっているかをコンパイラが確かめられないからである。
初めて使うときに初期化し、`spin::Mutex` で排他して共有する作りは、第3章の `WRITER` と同じである。

`print!` と `println!` にならって、シリアルポートに書くマクロも用意する。

`src/serial.rs`

```rust
#[doc(hidden)]
pub fn _print(args: ::core::fmt::Arguments) {
    use core::fmt::Write;
    SERIAL1
        .lock()
        .write_fmt(args)
        .expect("シリアルへの書き込みに失敗");
}

/// シリアルポート経由でホストに出力する
#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => {
        $crate::serial::_print(format_args!($($arg)*));
    };
}

/// シリアルポート経由でホストに出力し、改行する
#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial_print!("\n"));
    ($fmt:expr) => ($crate::serial_print!(concat!($fmt, "\n")));
    ($fmt:expr, $($arg:tt)*) => ($crate::serial_print!(
        concat!($fmt, "\n"), $($arg)*));
}
```

`SerialPort` は `core::fmt::Write` を実装しているので、`write_fmt` をそのまま呼べる。
`#[macro_export]` を付けたマクロはクレートの直下に置かれ、`crate::serial_println!` や、外からは `blog_os::serial_println!` で使える。

QEMU 側では、`test-args` の `-serial stdio` がシリアルポートの出力をホストの標準出力につなぐ。
テストの出力はすべてシリアルに出すので、画面はもう要らない。
`-display none` で QEMU のウィンドウを開かないようにしている。
ウィンドウが開かなければ、画面の無い CI のマシンでもテストを走らせられる。

## ライブラリと実行ファイルに分ける

ここまでのテストランナーや `exit_qemu` は、`src/main.rs` の中に書いても動く。
しかし、次の節で作る結合テストは `tests/` の下に置く別のクレートで、`src/main.rs` の中身を使えない。
`cargo` の結合テストから使えるのは、ライブラリクレートが公開しているものだけである。
そこで、カーネルの部品を `src/lib.rs` に移してライブラリにし、`src/main.rs` はそれを使う実行ファイルにする。

`src/lib.rs` の先頭は次のとおりである。

`src/lib.rs`

```rust
#![no_std]
#![cfg_attr(test, no_main)]
#![feature(custom_test_frameworks)]
#![test_runner(crate::test_runner)]
#![reexport_test_harness_main = "test_main"]

pub mod serial;
pub mod vga_buffer;

use core::panic::PanicInfo;
```

`vga_buffer` と `serial` をここで `pub mod` として持つ。
`src/main.rs` からは `mod vga_buffer;` が消え、代わりに `use blog_os::println;` でライブラリのマクロを使う。

`#![cfg_attr(test, no_main)]` は、テストのときだけ `#![no_main]` にする指定である。
`cargo test` はライブラリの中の `#[test_case]` も一つの実行ファイルにまとめてテストする（`cargo test --lib` で実行されるもの）。
そのときのライブラリは、`src/main.rs` と同じく `_start` から始まるカーネルとして起動しなければならない。
テストでないときのライブラリは普通のライブラリなので、`no_main` は要らない。

テストのときにだけ使う `_start` とパニックハンドラも、ライブラリに置く。

`src/lib.rs`

```rust
/// `cargo test --lib` のエントリポイント
#[cfg(test)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    test_main();
    loop {}
}

#[cfg(test)]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}
```

`#[unsafe(no_mangle)]` は、第1章で見たとおり edition 2024 での書き方である。

### テスト中のパニック

テストの中で `assert_eq!` が失敗するとパニックが起きる。
そのときは失敗を報告して、QEMU を失敗として終了させたい。
これを `test_panic_handler` として、ライブラリに用意する。

`src/lib.rs`

```rust
/// テスト中のパニック。失敗をシリアルに出して QEMU を終了する
pub fn test_panic_handler(info: &PanicInfo) -> ! {
    serial_println!("[failed]\n");
    serial_println!("Error: {}\n", info);
    exit_qemu(QemuExitCode::Failed);
    loop {}
}
```

`exit_qemu` の後に `loop {}` を置いているのは、関数の型が `!` で戻れないからである。
QEMU が終了すればこの行には来ないが、コンパイラはそれを知らない。

`src/main.rs` のパニックハンドラは、テストのときとそうでないときで分ける。

`src/main.rs`

```rust
/// パニックしたときに呼ばれる。メッセージを画面に出して止まる。
#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("{}", info);
    loop {}
}

#[cfg(test)]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    blog_os::test_panic_handler(info)
}
```

テストでないときは、これまでどおり画面にメッセージを出して止まる。

### テストの名前を出す

テストランナーは、テストを実行する前にその名前を出し、通ったら `[ok]` を出す。
テスト関数ごとにこの出力を書くのは面倒なので、トレイトにまとめる。

`src/lib.rs`

```rust
/// テストとして実行できるもの。関数名を出してから実行し、通れば [ok] を出す。
pub trait Testable {
    fn run(&self);
}

impl<T: Fn()> Testable for T {
    fn run(&self) {
        serial_print!("{}...\t", core::any::type_name::<T>());
        self();
        serial_println!("[ok]");
    }
}
```

引数を取らない関数はすべて `Fn()` を実装するので、`#[test_case]` を付けた関数はそのまま `Testable` になる。
`core::any::type_name::<T>()` は型の名前を文字列で返す。
関数の型の名前は、モジュールのパスを含む関数名（`blog_os::vga_buffer::test_println_simple` など）になる。
テスト関数がパニックすれば `self()` から戻らないので、`[ok]` は出ず、パニックハンドラが `[failed]` を出す。

テストランナーの引数の型 `&[&dyn Testable]` は、このトレイトのトレイトオブジェクトのスライスである。

## テストを書く

まず、`src/main.rs` に、仕組みが動くことを見るためだけの小さなテストを置く。

`src/main.rs`

```rust
#[test_case]
fn trivial_assertion() {
    assert_eq!(1, 1);
}
```

次に、第3章で作った VGA テキストバッファのテストを `src/vga_buffer.rs` に足す。

`src/vga_buffer.rs`

```rust
#[test_case]
fn test_println_simple() {
    println!("test_println_simple output");
}

#[test_case]
fn test_println_many() {
    for _ in 0..200 {
        println!("test_println_many output");
    }
}

#[test_case]
fn test_println_output() {
    let s = "Some test string that fits on a single line";
    println!("{}", s);
    for (i, c) in s.chars().enumerate() {
        // println! は最後に改行するので、書いた文字列は下から 2 行目にある
        let screen_char = WRITER.lock().buffer.chars[BUFFER_HEIGHT - 2][i].read();
        assert_eq!(char::from(screen_char.ascii_character), c);
    }
}
```

`test_println_simple` は、`println!` がパニックせずに戻ってくることを確かめる。
`test_println_many` は、画面の行数（25 行）より多い 200 行を書いて、スクロールの処理でパニックしないことを確かめる。

`test_println_output` は、書いた文字が本当にバッファに入ったかを読み戻して比べる。
第3章の `Writer` は一番下の行に書き、改行のたびに全体を 1 行上にずらす。
`println!` は最後に改行するので、書いた文字列は下から 2 行目（`BUFFER_HEIGHT - 2`）に移っている。
`buffer` は `Writer` の非公開のフィールドだが、テストは同じモジュールの中にあるので読める。

## 結合テスト

`src/` の中に書いたテストは、そのモジュールの内側から部品を一つずつ確かめる。
これに対して `tests/` の下には、ライブラリを外から使う **結合テスト** を置く。
結合テストのファイルは一つずつが独立したクレートになり、それぞれが別のカーネルとしてビルドされ、別々の QEMU で起動する。
そのため、どのファイルにも `_start` とパニックハンドラが要る。

### ブート直後の環境で動くか

一つ目の結合テスト `tests/basic_boot.rs` は、ブートした直後、何の初期化もしていない状態で `println!` が動くことを確かめる。

`tests/basic_boot.rs`

```rust
//! ブート直後の環境で println! が動くことを確かめる

#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(blog_os::test_runner)]
#![reexport_test_harness_main = "test_main"]

use blog_os::println;
use core::panic::PanicInfo;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    test_main();

    loop {}
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    blog_os::test_panic_handler(info)
}

#[test_case]
fn test_println() {
    println!("test_println output");
}
```

テストの中身は `test_println_simple` とほとんど同じである。
違いは、`src/main.rs` の `_start` が何をしていても、その影響を受けないことにある。
後の章で `_start` に初期化の処理を足していくと、`println!` が初期化の後でしか動かない、という壊れ方をしても `src/main.rs` のテストでは気付けない。
このテストは、そうした壊れ方を見つけるためのものである。

### パニックすべきときにパニックするか

二つ目の結合テスト `tests/should_panic.rs` は、逆に、パニックすれば成功とするテストである。
標準のテストの `#[should_panic]` に当たるものだが、custom_test_frameworks にはこの属性が無い。
テストランナーは、パニックを失敗として扱う作りになっているからである。

そこで、このテストではテストランナーを使わず、`_start` から直接テストの関数を呼ぶ。
`Cargo.toml` で、このテストのハーネスを無効にする。

`Cargo.toml`

```toml
[[test]]
name = "should_panic"
harness = false
```

`harness = false` にすると、`#[test_case]` の収集も `test_main` の生成も行われず、ファイルに書いたとおりのプログラムがそのまま実行される。

`tests/should_panic.rs`

```rust
//! パニックすべき処理が本当にパニックすることを確かめる。
//! パニックした時点で成功とするので、テストランナーを使わず（harness = false）直接呼ぶ。

#![no_std]
#![no_main]

use blog_os::{QemuExitCode, exit_qemu, serial_print, serial_println};
use core::panic::PanicInfo;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    should_fail();
    serial_println!("[test did not panic]");
    exit_qemu(QemuExitCode::Failed);
    loop {}
}

fn should_fail() {
    serial_print!("should_panic::should_fail...\t");
    assert_eq!(0, 1);
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial_println!("[ok]");
    exit_qemu(QemuExitCode::Success);
    loop {}
}
```

`should_fail` の `assert_eq!(0, 1)` が期待どおりパニックすれば、パニックハンドラが `[ok]` を出して QEMU を成功として終える。
パニックせずに戻ってきたら、`_start` が失敗として終える。
パニックが起きた後は先に進めないので、この形で書けるテストは一つのファイルに一つだけである。

## cargo test がエラーになる

ここまで書いて `cargo test` を実行すると、筆者の環境では大量のエラーが出てビルドが止まった。

```text
error[E0152]: duplicate lang item in crate `core`: `sized`
```

同じ形のエラーが、`sized` 以外の言語アイテムについても続く。
**言語アイテム**（lang item）は、`Sized` トレイトのようにコンパイラが特別扱いする型や関数で、普通は `core` が一つだけ定義する。
このエラーは、`core` が 2 回ビルドされ、両方がリンクされようとしていることを示している。

原因は、第1章から `Cargo.toml` に書いていた次の設定だった。

```toml
[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"
```

`cargo test` はテストのビルドに `test` プロファイルを使い、そこでは `panic` の設定が無視される。
すると、テスト対象のクレートはパニックの戦略が変わってビルドされる一方で、依存クレート向けには `dev` プロファイルの `panic = "abort"` が使われる。
`build-std` で `core` をビルドし直しているので、パニック戦略の違う `core` が二つできてしまう。

元記事もこのエラーに注記で触れていて、cargo の不具合（[cargo#7359](https://github.com/rust-lang/cargo/issues/7359)）によるものとしている。
対処としては、プロファイルの `panic = "abort"` を消すか、`.cargo/config.toml` の `[unstable]` に `panic-abort-tests = true` を足すかの二つが挙がっている。
この本では、設定を減らせる前者をとった。

プロファイルの設定は、もう要らない。
第2章で作ったターゲットの定義ファイル `x86_64-blog_os.json` に `"panic-strategy": "abort"` があり、このターゲット向けのビルドはプロファイルに関係なくパニック時に中断する。
`Cargo.toml` の `panic = "abort"` が必要だったのは、第1章でホストや `thumbv7em-none-eabihf` 向けにビルドしていたときだけである。
`[profile.dev]` と `[profile.release]` を消すと、`cargo test` が通るようになった。

## テストを実行する

`cargo test` を実行すると、テストのクレートごとにブートイメージが作られ、QEMU が起動する。
実際の出力から抜き出すと次のようになる。

```console
$ cargo test
Running: `qemu-system-x86_64 -drive format=raw,file=.../bootimage-blog_os-....bin -no-reboot -device isa-debug-exit,iobase=0xf4,iosize=0x04 -serial stdio -display none`
Running 3 tests
blog_os::vga_buffer::test_println_many...	[ok]
blog_os::vga_buffer::test_println_output...	[ok]
blog_os::vga_buffer::test_println_simple...	[ok]
     Running unittests src/main.rs (...)
Running 1 tests
blog_os::trivial_assertion...	[ok]
     Running tests/basic_boot.rs (...)
Running 1 tests
basic_boot::test_println...	[ok]
     Running tests/should_panic.rs (...)
should_panic::should_fail...	[ok]
```

`Running:` の行は、bootimage が QEMU を起動するときのコマンドラインである。
`test-args` に書いた引数が付いていることが分かる。
最初の 3 件がライブラリ（`src/lib.rs`）のテスト、次が `src/main.rs`、残りの二つが結合テストである。
`should_panic` はテストランナーを使っていないので、`Running 1 tests` の行が無い。

テストが失敗したときは、`test_panic_handler` が `[failed]` とパニックのメッセージをシリアルに出し、QEMU は終了コード 35 で終わる。
筆者は失敗するテストを実際に走らせた出力は確かめていないが、bootimage が 33 以外の終了コードを失敗として扱うので、`cargo test` も失敗として終わるはずである。

## CI でテストを走らせる

第2章から、GitHub Actions のワークフロー `.github/workflows/kernel.yml` でブートイメージのビルドを回している。
そこに、テストを走らせるジョブを足した。

`.github/workflows/kernel.yml`

```yaml
  test:
    name: Test
    runs-on: ubuntu-latest
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v7
      - name: Install QEMU
        run: sudo apt-get update && sudo apt-get install -y --no-install-recommends qemu-system-x86
      - run: rustup show active-toolchain
      - run: cargo install bootimage --locked
      - run: cargo test
```

CI のマシンには QEMU が入っていないので、apt で `qemu-system-x86` を入れてから `cargo test` を実行する。
`-display none` にしてあるので、画面の無いマシンでもそのまま動く。

## 元記事との違い

- 元記事のコードは `Cargo.toml` のプロファイルに `panic = "abort"` を残したまま進み、エラーが出た場合の対処を注記で示している。本書では `cargo test` で実際にエラーが出たので、プロファイルの設定を消した
- `uart_16550` は、元記事の 0.6 ではなく 0.3 を使った。0.6 ではシリアルポートの型が `Uart16550Tty` になるなど API が異なるので、元記事の `serial.rs` とは書き方が違う
- CI（GitHub Actions）でテストを走らせるジョブを足した

次の章からは、割り込みに進む。
まず、CPU がプログラムの誤りなどを知らせる例外を受け取れるようにし、ここで作ったテストの仕組みでその動作を確かめる。
