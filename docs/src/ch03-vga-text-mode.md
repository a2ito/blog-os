# VGA テキストモード

> 元記事：[VGA Text Mode](https://os.phil-opp.com/vga-text-mode/)

前の章では、`0xb8000` を生ポインタに変換し、`unsafe` ブロックの中で1バイトずつ書き込んで `Hello World!` を出した。
この方法では、書き込む位置を誤ってもコンパイラは何も言わないし、数値を表示したければ自分で文字列に変換しなければならない。
この章では、VGA テキストバッファを Rust の型で表し、`unsafe` を一か所に閉じ込めた書き込み用のインターフェースを作る。
最後には、普段の Rust と同じ `println!` マクロで画面に文字を出せるようにし、パニックのメッセージも画面に表示する。

## VGA テキストバッファの形

**VGA テキストモード** は、画面を文字の格子として扱う表示モードである。
画面は25行80列の格子で、各マスに1文字ずつ表示される。
表示される内容は、物理アドレス `0xb8000` から始まる **VGA テキストバッファ** に置かれていて、1マスにつき2バイトを使う。

| ビット | 内容 |
| --- | --- |
| 0〜7 | 文字のコード |
| 8〜11 | 文字の色（前景色） |
| 12〜14 | 背景色 |
| 15 | 点滅 |

1バイト目は表示する文字のコードである。
厳密には ASCII そのものではなく、ASCII を土台に罫線や記号などを足した **コードページ 437** という文字セットだが、表示可能な ASCII の範囲（`0x20` から `0x7e`）は ASCII と同じである。
2バイト目は色を表し、下位4ビットが前景色、続く3ビットが背景色、最上位ビットが点滅の指定である。

色は次の16色から選ぶ。

| 番号 | 色 | 番号 | 色 |
| --- | --- | --- | --- |
| 0x0 | 黒 | 0x8 | 暗い灰色 |
| 0x1 | 青 | 0x9 | 明るい青 |
| 0x2 | 緑 | 0xa | 明るい緑 |
| 0x3 | シアン | 0xb | 明るいシアン |
| 0x4 | 赤 | 0xc | 明るい赤 |
| 0x5 | マゼンタ | 0xd | ピンク |
| 0x6 | 茶 | 0xe | 黄 |
| 0x7 | 明るい灰色 | 0xf | 白 |

右の列の8色は、左の列の色の番号に `0x8` を足したものである。
この4ビット目は「明るさ」のビットで、たとえば青（`0x1`）を明るい青（`0x9`）にする。
前の章で使った `0xb` は、シアン（`0x3`）を明るくした明るいシアンだった。
背景色には3ビットしか割り当てられていないので、背景に使えるのは左の列の8色である。

VGA テキストバッファは、普通のメモリ（RAM）ではない。
`0xb8000` へのアクセスは、RAM ではなく VGA のハードウェアに届き、そこに書いた内容がそのまま画面に反映される。
このように、メモリのアドレスを通してデバイスを読み書きする仕組みを **メモリマップド I/O** と呼ぶ。
カーネルからは、普通のメモリと同じように読み書きすればよい。

## Rust の型で表す

VGA テキストバッファを扱うコードは、新しいモジュール `vga_buffer` にまとめる。
`src/main.rs` に `mod vga_buffer;` を書き、`src/vga_buffer.rs` を作る。
`src/main.rs` の変更は後でまとめて示す。

### 色

まず、16色を列挙型で表す。

`src/vga_buffer.rs`

```rust
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Color {
    Black = 0,
    Blue = 1,
    Green = 2,
    Cyan = 3,
    Red = 4,
    Magenta = 5,
    Brown = 6,
    LightGray = 7,
    DarkGray = 8,
    LightBlue = 9,
    LightGreen = 10,
    LightCyan = 11,
    LightRed = 12,
    Pink = 13,
    Yellow = 14,
    White = 15,
}
```

各列挙子に、VGA での色の番号を明示的に割り当てている。
`#[repr(u8)]` を付けると、列挙型が `u8` として表現されるので、`as u8` で番号を取り出せる。
色の番号は4ビットで足りるが、Rust に4ビットの整数型は無いので `u8` にしている。

`#[allow(dead_code)]` は、使っていない列挙子があるという警告を止める。
この章で使う色は2色だけなので、付けておかないと残りの14色すべてに警告が出る。
`derive` で `Copy` などを実装しているのは、色を値として気軽にコピーし、比較し、デバッグ出力できるようにするためである。

### 色の組

前景色と背景色を組み合わせた1バイトを、`ColorCode` という型で表す。

`src/vga_buffer.rs`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct ColorCode(u8);

impl ColorCode {
    const fn new(foreground: Color, background: Color) -> ColorCode {
        ColorCode((background as u8) << 4 | (foreground as u8))
    }
}
```

`ColorCode::new` は、背景色を4ビット左にずらし、前景色と OR を取って1バイトにまとめる。
点滅のビット（最上位ビット）は、背景色が `0x7` 以下である限り0のままになる。

`#[repr(transparent)]` は、`ColorCode` のメモリ上の表現を中身の `u8` と完全に同じにする指定である。
`ColorCode` は VGA テキストバッファに直接置かれるので、余計な詰め物などが入ると困る。
`new` を `const fn` にしているのは、後で `static` の初期化に使うためである。

### 1マスぶんの文字

1マスぶんの2バイトを、`ScreenChar` という構造体で表す。

`src/vga_buffer.rs`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
struct ScreenChar {
    ascii_character: u8,
    color_code: ColorCode,
}
```

Rust の構造体は、デフォルトではフィールドの並び順が保証されない。
コンパイラが詰め物を減らすために順番を入れ替えることがあるからである。
`#[repr(C)]` を付けると、C の構造体と同じく、フィールドが書いた順にメモリに並ぶ。
これで、1バイト目が文字のコード、2バイト目が色という並びが保証される。

### 画面全体

画面全体は、`ScreenChar` の25行80列の2次元配列として表す。

`src/vga_buffer.rs`

```rust
const BUFFER_HEIGHT: usize = 25;
const BUFFER_WIDTH: usize = 80;

/// 0xb8000 にマップされた VGA テキストバッファ
#[repr(transparent)]
struct Buffer {
    chars: [[Volatile<ScreenChar>; BUFFER_WIDTH]; BUFFER_HEIGHT],
}
```

配列の要素が `ScreenChar` ではなく `Volatile<ScreenChar>` になっている理由は、少し後の節で説明する。
ここでも `#[repr(transparent)]` を付け、`Buffer` のメモリ上の表現が中の配列と同じになるようにしている。
Rust の配列は要素を隙間なく並べるので、この配列は `0xb8000` から始まる4000バイト（25 × 80 × 2）にぴったり重なる。

## Writer

画面に文字を書き込む役目を、`Writer` という型に持たせる。

`src/vga_buffer.rs`

```rust
pub struct Writer {
    column_position: usize,
    color_code: ColorCode,
    buffer: &'static mut Buffer,
}
```

`Writer` は、常に画面の一番下の行に書き込む。
行が埋まるか改行が来たら、画面全体を1行上にずらし、また一番下の行に書く。
`column_position` は、一番下の行のどの列まで書いたかを覚えておく。
`color_code` は、これから書く文字の色である。

`buffer` は VGA テキストバッファへの参照である。
寿命の `'static` は、この参照がプログラムの実行中ずっと有効であることを表す。
VGA テキストバッファはカーネルが動いている間ずっと同じアドレスにあるので、`'static` で正しい。

### 1バイトを書く

`src/vga_buffer.rs`

```rust
impl Writer {
    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            byte => {
                if self.column_position >= BUFFER_WIDTH {
                    self.new_line();
                }
                let row = BUFFER_HEIGHT - 1;
                let col = self.column_position;
                self.buffer.chars[row][col].write(ScreenChar {
                    ascii_character: byte,
                    color_code: self.color_code,
                });
                self.column_position += 1;
            }
        }
    }

    // ...
}
```

`write_byte` は、改行文字なら改行し、それ以外ならその文字を一番下の行の `column_position` の列に書き込む。
行の右端まで書いていたら、先に改行してから書く。

前の章と違い、ここには `unsafe` が無い。
`self.buffer.chars[row][col]` は普通の配列の添字アクセスなので、範囲外の添字を渡すとパニックになり、VGA テキストバッファの外を書き換えることはない。

### 文字列を書く

`src/vga_buffer.rs`

```rust
    pub fn write_string(&mut self, s: &str) {
        for byte in s.bytes() {
            match byte {
                // 表示可能な ASCII と改行
                0x20..=0x7e | b'\n' => self.write_byte(byte),
                // それ以外は ■ (0xfe) で代用
                _ => self.write_byte(0xfe),
            }
        }
    }
```

`write_string` は、文字列を1バイトずつ `write_byte` に渡す。

Rust の文字列は UTF-8 で表されているが、VGA テキストバッファが表示できるのはコードページ 437 の文字だけである。
UTF-8 では ASCII 以外の文字は複数バイトで表されるので、そのバイトをそのまま書き込むと、コードページ 437 の無関係な文字が表示されてしまう。
そこで、表示可能な ASCII（空白 `0x20` から `~` `0x7e` まで）と改行だけをそのまま書き、それ以外のバイトは `■` で代用する。
`■` は、コードページ 437 で `0xfe` にあたる文字である。
たとえば `ö` は UTF-8 で2バイトなので、`■` が二つ並ぶことになる[^unicode]。

[^unicode]: 本書ではこの代用の表示を画面で確かめてはいない。元記事には、`Hello ` に続けて `"Wörld!"` を書き込み、`Hello W■■rld!` と表示された画面が載っている。

## volatile で書き込みを残す

`Writer` は VGA テキストバッファに書き込むだけで、書き込んだ内容を読み返すことはない。
コンパイラから見ると、これは「書いたきり誰も読まないメモリ」であり、そうした書き込みは無駄なものとして最適化で消してよいことになっている。
コンパイラは、そのアドレスへの書き込みが画面に文字を出すという副作用を持つことを知らないからである。
いまのコードでは消されないかもしれないが、将来の Rust のコンパイラがより積極的に最適化するようになれば、消される可能性がある。

これを防ぐには、書き込みを **volatile** な操作として行う。
volatile な読み書きは、副作用を持つ可能性があるものとしてコンパイラに扱わせ、最適化で消したり順番を入れ替えたりさせない。

Rust では `core::ptr::write_volatile` などの関数で volatile な読み書きができるが、毎回呼ぶのは手間で、呼び忘れも起きやすい。
そこで、元記事と同じく `volatile` クレートを使う。
このクレートの `Volatile<T>` は `T` を包む型で、`read` と `write` のメソッドを通してしか中身にアクセスできず、その読み書きは常に volatile になる。
`Buffer` の要素を `Volatile<ScreenChar>` にしたのはこのためで、`write_byte` では `=` で代入する代わりに `write` メソッドを呼んでいた。

`Cargo.toml` の依存に `volatile` を加える。

`Cargo.toml`

```toml
[dependencies]
bootloader = "0.9"
volatile = "0.2.6"
# ...
```

`volatile` は 0.2.6 を指定する。
0.4 以降の版は API が大きく変わっていて、この章のコードのままでは使えないからである。

## 改行とスクロール

`write_byte` から呼んでいた `new_line` と、それが使う `clear_row` を実装する。

`src/vga_buffer.rs`

```rust
    fn new_line(&mut self) {
        for row in 1..BUFFER_HEIGHT {
            for col in 0..BUFFER_WIDTH {
                let character = self.buffer.chars[row][col].read();
                self.buffer.chars[row - 1][col].write(character);
            }
        }
        self.clear_row(BUFFER_HEIGHT - 1);
        self.column_position = 0;
    }

    fn clear_row(&mut self, row: usize) {
        let blank = ScreenChar {
            ascii_character: b' ',
            color_code: self.color_code,
        };
        for col in 0..BUFFER_WIDTH {
            self.buffer.chars[row][col].write(blank);
        }
    }
```

`new_line` は、2行目から最終行までのすべての文字を1行ずつ上にコピーする。
一番上の行は上書きされて消える。
そのあと、一番下の行を `clear_row` で空白で埋め、`column_position` を行頭に戻す。
`clear_row` は、指定した行のすべてのマスに空白を書き込む。

コピーの読み出しにも `Volatile` の `read` を使っている。
`Volatile` で包んだ値は、`read` を通さないと取り出せない。

## core::fmt::Write を実装する

`Writer` にはもう一つ足りないものがある。
いまのままでは、整数や浮動小数点数を表示するには、自分で文字列に変換してから `write_string` に渡すしかない。

Rust のフォーマットの仕組み（`format_args!` や `write!` マクロ）は `core::fmt` にあり、`std` を外しても使える。
`core::fmt::Write` トレイトを実装した型には、`write!` マクロでフォーマットした文字列を書き込める。
実装が必須なメソッドは `write_str` だけである。

`src/vga_buffer.rs`

```rust
impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_string(s);
        Ok(())
    }
}
```

`write_string` は失敗しないので、常に `Ok(())` を返す。
これで、`write!(writer, "{} と {}", 42, 1.0 / 3.0)` のように、数値を含む文字列も書けるようになる。

## グローバルな WRITER

`Writer` を使うたびに作り直すのでは不便なので、カーネルのどこからでも使える一つの `Writer` を用意したい。
最初に思いつくのは、`static` で定義することだろう。

```rust
pub static WRITER: Writer = Writer {
    column_position: 0,
    color_code: ColorCode::new(Color::Yellow, Color::Black),
    buffer: unsafe { &mut *(0xb8000 as *mut Buffer) },
};
```

しかし、これは二つの理由でうまくいかない。

### 初期化のタイミング

一つ目の理由は、`static` の初期化がいつ行われるかにある。
普通の変数は実行時に初期化されるが、`static` は **コンパイル時** に初期化される。
`static` の初期化式を評価するのは、Rust のコンパイラの中の **const 評価器** である。
`ColorCode::new` は `const fn` にしてあるので、const 評価器で評価できる。
しかし、`&mut *(0xb8000 as *mut Buffer)` は通らない。
筆者の環境（2026年12月の nightly）では、次のエラーになった。

```text
error[E0080]: constructing invalid value of type Writer: at .buffer, encountered a dangling reference (0xb8000[noalloc] has no provenance)
```

const 評価器にとって、`0xb8000` は数値から作っただけのアドレスで、その先に評価器が知っているメモリは無い。
そのため、そこを指す参照を `static` に入れることを未定義動作として拒む。
元記事に載っているエラーはこれとは違う（`E0396` など）が、コンパイル時に初期化できないという点は同じである。

この問題は、初期化をコンパイル時ではなく実行時に行えば避けられる。
`lazy_static` クレートの `lazy_static!` マクロで定義した `static` は、コンパイル時には初期化されず、最初に使われたときに実行時に初期化される。
実行時の初期化なので、初期化式の中で何をしてもよい。

### 書き換えと同期

二つ目の理由は、`WRITER` が書き換えられないことである。
`Writer` のメソッドはすべて `&mut self` を取るが、`static` からは共有参照 `&` しか取り出せない。

`static mut` にすれば可変参照を取り出せるが、`static mut` を読み書きするたびに `unsafe` が必要になる。
複数の箇所から同時に書き換えると、データ競合が起きうるからである。
まだスレッドも割り込みも無いのでいまは競合しないが、後の章で割り込みを扱うようになれば、割り込みハンドラから画面に書き込むことになる。

安全に書き換えるには、**排他制御** の仕組みで包むのが定石である。
`std` には `Mutex` があるが、`std` の `Mutex` は、ロックが取れないときにスレッドを眠らせるという、OS の機能を前提にした仕組みを使っている。
このカーネルにはまだスレッドという概念すら無い。

そこで、**スピンロック** を使う。
スピンロックは、ロックが取れるまで眠らずにループで待ち続ける排他制御である。
CPU の時間を無駄に使うが、OS の機能を何も必要としない。
`spin` クレートが、スピンロックを使った `Mutex` を提供している。

### lazy_static と spin::Mutex で定義する

`Cargo.toml` に `spin` と `lazy_static` を加える。

`Cargo.toml`

```toml
[dependencies]
bootloader = "0.9"
volatile = "0.2.6"
spin = "0.9"
lazy_static = { version = "1.5", features = ["spin_no_std"] }
```

`lazy_static` は、初期化が一度しか行われないことを保証するために、デフォルトでは `std` の同期の仕組みを使う。
`spin_no_std` フィーチャーを有効にすると、代わりに `spin` を使うようになり、`std` が無くても使える。

`WRITER` の定義は次のとおりである。

`src/vga_buffer.rs`

```rust
lazy_static! {
    pub static ref WRITER: Mutex<Writer> = Mutex::new(Writer {
        column_position: 0,
        color_code: ColorCode::new(Color::Yellow, Color::Black),
        buffer: unsafe { &mut *(0xb8000 as *mut Buffer) },
    });
}
```

`Writer` を `spin::Mutex` で包み、`lazy_static!` の中で定義している。
文字の色は黒地に黄色である。

VGA テキストバッファを指す生ポインタを参照に変換する部分は、ここでも `unsafe` である。
しかし、`unsafe` はこの一か所だけになった。
`0xb8000` が VGA テキストバッファの正しいアドレスであることさえ確かなら、あとのコードはすべて安全な Rust で書けている。

`WRITER` を使う側は、`WRITER.lock()` でロックを取って `Writer` への可変参照を得る。
ロックは、`lock()` が返した値がスコープを抜けるときに自動で外れる。

ここまでで使ったものを、`src/vga_buffer.rs` の先頭で読み込んでおく。

`src/vga_buffer.rs`

```rust
use core::fmt;
use lazy_static::lazy_static;
use spin::Mutex;
use volatile::Volatile;
```

## println! マクロ

最後に、`WRITER` を使う `print!` と `println!` のマクロを定義する。
これで、`std` を使う普通の Rust のプログラムと同じ書き方で、画面に文字を出せるようになる。

`src/vga_buffer.rs`

```rust
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::vga_buffer::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    WRITER.lock().write_fmt(args).expect("VGA への書き込みに失敗");
}
```

マクロの形は、`std` の `print!` と `println!` とほぼ同じである。
`print!` は、受け取った引数を `format_args!` でフォーマットの材料（`fmt::Arguments`）にまとめ、`_print` に渡す。
`println!` は、引数が無ければ改行だけを、あれば末尾に改行を付けて `print!` を呼ぶ。

`#[macro_export]` を付けたマクロは、定義したモジュールではなくクレートのルートに置かれる。
そのため、使う側は `crate::println!` で呼べ、`vga_buffer` モジュールの中にあることを意識しなくてよい。
マクロの中で `_print` や `print!` を `$crate::` から書いているのも同じ理由で、どのモジュールからマクロを使っても、正しい場所を指すようにするためである。

`_print` は、`WRITER` のロックを取り、`fmt::Write` の `write_fmt` でフォーマットした文字列を書き込む。
`write_fmt` は `fmt::Write` トレイトのメソッドなので、トレイトを `use` しておく必要がある。
`write_fmt` が返す `Result` は、`write_str` が常に `Ok` を返すので失敗しないはずだが、念のため `expect` で失敗したらパニックするようにしている。
`_print` はマクロから呼ぶために `pub` にしているが、直接呼ぶものではないので `#[doc(hidden)]` でドキュメントから隠す。

## main.rs から使う

`src/main.rs` を書き換え、`println!` で `Hello World!` を出す。

`src/main.rs`

```rust
#![no_std] // 標準ライブラリをリンクしない
#![no_main] // Rust の通常のエントリポイント（main）を使わない

mod vga_buffer;

use core::panic::PanicInfo;

/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");

    loop {}
}

/// パニックしたときに呼ばれる。メッセージを画面に出して止まる。
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("{}", info);
    loop {}
}
```

前の章で `0xb8000` に直接書き込んでいた `HELLO` とループは消え、`println!` の一行になった。
`"Hello World{}"` と `"!"` に分けて書いているのは、フォーマットの引数が働いていることを確かめるためである。

`cargo run` で起動すると、画面の下から2行目に黄色で `Hello World!` が表示される。

![QEMU の画面の下端に黄色で Hello World! と表示されている](images/ch03-println.png)

前の章では左上に表示されていたが、`Writer` は一番下の行に書くので、表示される位置が変わった。
`println!` は最後に改行するので、書いた行は1行上にずれ、一番下の行は空になる。
画面の残りの部分は黒いままである。

## パニックのメッセージを画面に出す

`println!` が使えるようになったので、パニックハンドラでもメッセージを表示できる。
上の `src/main.rs` では、パニックハンドラで引数の `info` を `println!("{}", info)` で表示している。
`PanicInfo` は `Display` を実装していて、パニックが起きた場所とメッセージをまとめて表示する。

試しに、`_start` の `println!` の後に `panic!` を書き足して起動してみる。

`src/main.rs`

```rust
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");
    panic!("Some panic message");
    // ...
}
```

画面には、`Hello World!` の後に、パニックした場所（`src/main.rs` の `panic!` を書いた行と列）とメッセージが表示された。

![Hello World! の下に panicked at src/main.rs:12:5: と Some panic message が表示されている](images/ch03-panic.png)

いまの Rust の `PanicInfo` は、`panicked at ファイル:行:列:` の後で改行し、次の行にメッセージを表示する。
元記事の画面では `panicked at 'Some panic message', src/main.rs:28:5` のように、メッセージと場所が一行に並んでいる。
`PanicInfo` の表示の形式が、元記事の書かれた後に変わったためである。

確かめたら、`panic!` の行は消しておく。
この章の最終的な `_start` は、`println!("Hello World{}", "!");` だけを呼ぶ形である。

## 元記事との違い

- `spin` は元記事の 0.5.2 ではなく 0.9 を、`lazy_static` は 1.0 ではなく 1.5 を使った。この章のコードは書き換えずにそのまま動いた
- パニックのメッセージの表示形式が、元記事の画面と異なる。いまの Rust では `panicked at ファイル:行:列:` の後に改行してメッセージを表示する
- `_print` では、`write_fmt` の結果を元記事の `unwrap` ではなく `expect` で処理し、失敗したときのメッセージを付けた
- 元記事は、`WRITER` を作る前に `Writer` を手で作って書き込む試験用の関数を経由しているが、本書ではその段階を省き、`WRITER` と `println!` まで一気に作った

次の章では、ここで作った `println!` を土台に、`cargo test` でカーネルのテストを QEMU 上で走らせ、結果をホストに返す仕組みを作る。
