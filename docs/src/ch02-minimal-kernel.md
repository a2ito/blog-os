# 最小のカーネル

> 元記事：[A Minimal Rust Kernel](https://os.phil-opp.com/minimal-rust-kernel/)

前の章では、OS に頼らずにビルドできる Rust のバイナリを作った。
しかし、そのバイナリは ARM の組み込み向けで、しかもどこからも起動されない。
この章では、x86_64 の PC で起動できるカーネルを作り、QEMU の画面に `Hello World!` を出す。

そのためには、PC の電源を入れてからカーネルが動き出すまでに何が起きるかを知っておく必要がある。
その流れを確認してから、ツールチェーンを nightly に切り替え、x86_64 向けの OS の無いターゲットを自分で定義し、ブートローダと組み合わせて起動できるディスクイメージを作る。

## 電源を入れてからカーネルが動くまで

PC の電源を入れると、最初にマザーボードの ROM に書き込まれた **ファームウェア** が動く。
ファームウェアは、ハードウェアの自己診断を行い、使えるメモリを調べ、CPU やデバイスを初期化する。
そのあと、起動できるディスクを探し、そこからカーネルを読み込む役目のプログラムに制御を渡す。

x86 の PC のファームウェアには、**BIOS**（Basic Input/Output System）と **UEFI**（Unified Extensible Firmware Interface）の二つの規格がある。
BIOS は1980年代からある古い規格で、仕組みが単純な一方、制約が多い。
UEFI は新しい規格で機能が多いが、そのぶん準備することも多い。
本書では BIOS で起動する[^uefi]。
いまの UEFI のマシンの多くも、BIOS をまねる互換モードを持っている。

[^uefi]: 本書で使う `bootloader` クレートの 0.9 系は UEFI に対応していない。はじめにの脚注で触れた元記事の第3版では、UEFI での起動も扱う予定になっている。

### BIOS からブートローダへ

BIOS は、起動できるディスクを見つけると、その先頭の512バイトをメモリに読み込んで実行する。
この512バイトに収まるプログラムが **ブートローダ** の入口である。
多くのブートローダは512バイトには収まらないので、最初の小さな部分が、ディスクから残りの部分を読み込むという二段構えになっている。

ブートローダの仕事は、カーネルのイメージをディスクからメモリに読み込み、カーネルに制御を渡すことである。
x86_64 では、その途中で CPU の動作モードを切り替える必要がある。
x86 の CPU は、互換性のために、電源投入直後は1978年の 8086 と同じ16ビットの **リアルモード** で動いている。
ブートローダはこれを32ビットの **プロテクトモード** に切り替え、さらに64ビットの **ロングモード** に切り替える。
64ビットのレジスタやすべてのメモリが使えるのは、ロングモードに入ってからである。
ブートローダは、メモリのどの領域が使えるかといった情報も BIOS から集めて、カーネルに渡す。

ブートローダを自分で書くには、アセンブリで BIOS とやりとりする地味な作業が多く、本書の主題から外れる。
そこで、ブートローダは既存のものを使う。

### Multiboot を使わない理由

ブートローダとカーネルの間の取り決めを OS ごとに作らなくて済むように、Free Software Foundation が1995年に **Multiboot** という規格を作った。
Multiboot に従ったカーネルは、Linux でよく使われる GRUB などの Multiboot に対応したブートローダから起動できる。

ただし、元記事によれば、Multiboot には次のような難点がある。
32ビットのプロテクトモードまでしか面倒を見てくれず、ロングモードへの切り替えはカーネルが自分で行う必要がある。
カーネルの側に合わせ込みを求める設計で、資料も少ない。
また、ディスクイメージを作るには、開発するマシンに GRUB を入れる必要がある。

本書では元記事と同じく、Rust で書かれた `bootloader` クレートと、それを使ってディスクイメージを作る `bootimage` というツールを使う。
`bootloader` は、ロングモードへの切り替えまで済ませてからカーネルの `_start` を呼んでくれる。

## nightly に切り替える

この章からは、Rust の nightly 版のコンパイラを使う。
はじめにの脚注で述べたとおり、自作のターゲット向けに `core` をビルドし直す機能などは nightly にしか無いからである。

プロジェクトで使うツールチェーンは、リポジトリの直下に置いた `rust-toolchain.toml` で固定する。
rustup はこのファイルを読み、このディレクトリの中では指定されたツールチェーンを使う（無ければ自動で入れる）。

`rust-toolchain.toml`

```toml
[toolchain]
channel = "nightly"
components = ["rust-src", "llvm-tools-preview"]
```

`components` には、nightly のコンパイラ本体のほかに必要な部品を書く。

- **`rust-src`**：標準ライブラリのソースコード。自作のターゲット向けに `core` をビルドし直すときに使う
- **`llvm-tools-preview`**：LLVM のツール群。`bootimage` がブートローダをビルドするときに使う

この二つも、後の節で使う。
`rustc --version` の出力の末尾に `-nightly` が付いていれば、切り替わっている。

## x86_64 向けのターゲットを定義する

前の章では、OS の無いターゲットとして `thumbv7em-none-eabihf` を使った。
x86_64 で OS の無いターゲットも Rust に用意されているが、カーネル向けに細かい設定を変えたいので、本書ではターゲットを自分で定義する。

Rust は、ターゲットの定義を JSON ファイルで受け取れる。
次がこのカーネル用のターゲット定義である。

`x86_64-blog_os.json`

```json
{
    "llvm-target": "x86_64-unknown-none",
    "data-layout": "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
    "arch": "x86_64",
    "target-endian": "little",
    "target-pointer-width": 64,
    "target-c-int-width": 32,
    "os": "none",
    "executables": true,
    "linker-flavor": "ld.lld",
    "linker": "rust-lld",
    "panic-strategy": "abort",
    "disable-redzone": true,
    "features": "-mmx,-sse,+soft-float",
    "rustc-abi": "softfloat"
}
```

項目が多いので、役割ごとに分けて見ていく。

### アーキテクチャを表す項目

前半の項目は、どの CPU 向けのコードを生成するかを表す。

- **`llvm-target`**：コード生成を担う LLVM に渡すターゲットトリプル。OS の部分を `none` にしている
- **`data-layout`**：整数やポインタの大きさ、アラインメントを LLVM に伝える文字列。x86_64 で決まった値なので、そのまま写せばよい
- **`arch`**、**`target-endian`**：アーキテクチャとバイト順（リトルエンディアン）
- **`target-pointer-width`**、**`target-c-int-width`**：ポインタと C の `int` のビット幅
- **`os`**：OS の名前。`none` にして、下に OS が無いことを表す
- **`executables`**：このターゲット向けに実行ファイルを作れるようにする

`target-pointer-width` は、文字列ではなく整数で書く。
以前は `"64"` のように文字列で書いていたが、最近の nightly では整数で書く。

### リンカ

前の章のリンカエラーは、ホストのリンカが C のランタイムを探しに行くことが原因だった。
ここでは、ホストのリンカを使わず、Rust のツールチェーンに含まれている LLD（LLVM のリンカ）を使う。

```json
    "linker-flavor": "ld.lld",
    "linker": "rust-lld",
```

`rust-lld` はどのホストでも同じように動くので、macOS でも Linux 向けと同じ形式でリンクできる。
`ld.lld` という指定により、Linux の慣習に沿った形式でリンクされるので、エントリポイントの名前も前の章と同じ `_start` でよい。

### パニック

```json
    "panic-strategy": "abort",
```

このターゲットではアンワインドをサポートせず、パニックしたらアボートすることを宣言する。
前の章で `Cargo.toml` に書いた `panic = "abort"` と同じ効果だが、ターゲットに書いておくと、後で `core` をビルドし直すときにも適用される。

### レッドゾーン

```json
    "disable-redzone": true,
```

x86_64 の呼び出し規約（System V ABI）には、**レッドゾーン** という最適化がある。
関数は、スタックポインタより下の128バイトを、スタックポインタを動かさずに一時的な作業場所として使ってよい、という取り決めである。
呼び出し先の関数を持たない関数は、これによりスタックポインタを調整する命令を省ける。

OS の上で動くプログラムにとっては無害な最適化だが、カーネルでは問題になる。
後の章で割り込みを扱うようになると、CPU は割り込みが起きた時点のスタックに情報を積んでから割り込みハンドラを呼ぶ。
このとき、関数がレッドゾーンに置いていたデータが上書きされて壊れる。
これを防ぐために、レッドゾーンを使わないようにしておく[^redzone]。

[^redzone]: 元記事には、レッドゾーンの問題を図で説明した別の記事「Disable the Red Zone」がある。

### SIMD と浮動小数点数

```json
    "features": "-mmx,-sse,+soft-float",
    "rustc-abi": "softfloat"
```

`features` は、CPU の拡張機能を有効にしたり無効にしたりする。
先頭の `-` は無効、`+` は有効を表す。

`mmx` と `sse` は **SIMD**（Single Instruction Multiple Data）命令の拡張である。
SIMD は一つの命令で複数のデータをまとめて処理する仕組みで、専用の大きなレジスタを使う。
カーネルで SIMD を使うと、割り込みのたびにこの大きなレジスタの中身を保存し、元に戻す必要があり、割り込みの処理が遅くなる。
そこで、カーネルでは SIMD を無効にする。

ただし、x86_64 では浮動小数点数の計算にも SSE のレジスタを使うのが標準である。
SSE を無効にしたままでは、浮動小数点数を使うコード（`core` の中にもある）がコンパイルできない。
`+soft-float` は、浮動小数点数の計算を、普通の整数演算で組み立てたソフトウェアの関数で行わせる。

`rustc-abi` は、この `soft-float` に合わせた関数の呼び出し規約を使うことを rustc に伝える項目である。
浮動小数点数の引数をどのレジスタで受け渡すかが、SSE を使うかどうかで変わるからである。

## カーネルをビルドする

ターゲットができたので、`src/main.rs` はそのままで、このターゲット向けにビルドしてみる。

```console
$ cargo build --target x86_64-blog_os.json
```

このビルドは、すぐには通らない。
以下、出たエラーを順に片付ける。

### JSON のターゲットを使う許可

最初のエラーは次のものである。

```console
error: .json target specs require -Zjson-target-spec to be added to the cargo invocation
```

JSON でターゲットを定義する形式はまだ安定しておらず、最近の nightly では、使うことを明示的に許可しなければならない。
エラーメッセージのとおり `-Zjson-target-spec` を毎回付けてもよいが、Cargo の設定ファイル `.cargo/config.toml` の `[unstable]` の表に書いておけば、毎回付けなくて済む。

`.cargo/config.toml`

```toml
[unstable]
# JSON で書いた自作ターゲットを使えるようにする（最近の nightly では明示が必要）
json-target-spec = true
# ...
```

`[unstable]` には、nightly の Cargo でしか使えない機能の設定を書く。
`.cargo/config.toml` の全体は、この章の後の節で示す。

### rustc-abi の値

`rustc-abi` の値を誤ると、ターゲット定義の読み込みでエラーになる。
筆者は最初、`rustc-abi` に `"x86-softfloat"` と書いていて、次のエラーが出た。

```console
error loading target specification: rustc-abi: invalid rustc abi: 'x86-softfloat'. allowed values: 'softfloat', 'x86-sse2', 'powerpc-spe', 'sparc-v8plus'
```

エラーメッセージに使える値の一覧が出ているので、元記事どおり `"rustc-abi": "softfloat"` に直せばよい。

### core をビルドし直す

ターゲット定義が読み込めるようになっても、まだビルドは通らない。
`std` を外しても `core` は使っていて、その `core` はターゲットごとにコンパイル済みのものが rustup で配布されている。
しかし、自分で定義したターゲット向けのコンパイル済みの `core` はどこにも無い。

そこで、Cargo の `build-std` という機能を使い、`core` を自分のターゲット向けにソースからビルドする。
このとき使われるソースが、`rust-toolchain.toml` で入れた `rust-src` である。

`.cargo/config.toml`

```toml
# ...
# core と compiler_builtins を自作ターゲット向けにビルドし直す
build-std = ["core", "compiler_builtins"]
# ...
```

`compiler_builtins` は、`core` が依存している低レベルの関数（ターゲットの CPU に命令が無い演算の実装など）を集めたクレートである。

### メモリ関数を用意する

Rust のコンパイラは、メモリのコピーや初期化に `memcpy`、`memset`、`memcmp` といった関数があることを前提にしている。
構造体を代入するだけでも、コンパイラが `memcpy` の呼び出しを生成することがある。
普通の環境では C の標準ライブラリがこれらの関数を提供するが、このカーネルには C の標準ライブラリが無い。

`compiler_builtins` には、これらのメモリ関数の Rust による実装が入っている。
ただし、C の標準ライブラリの実装とぶつからないよう、デフォルトでは無効になっている。
`build-std-features` で `compiler-builtins-mem` を指定すると、有効になる。

`.cargo/config.toml`

```toml
# ...
# memcpy などのメモリ関数を compiler_builtins に用意させる
build-std-features = ["compiler-builtins-mem"]
# ...
```

### ターゲットを毎回指定しない

毎回 `--target x86_64-blog_os.json` と打つのは面倒なので、デフォルトのターゲットとして設定しておく。

`.cargo/config.toml`

```toml
# ...
[build]
target = "x86_64-blog_os.json"
# ...
```

これで、`cargo build` だけで自作ターゲット向けにビルドされる。
ビルドの成果物は `target/x86_64-blog_os/debug/` に置かれる。

## 画面に文字を出す

ビルドできるようになったので、カーネルに仕事をさせる。
最初の仕事は、画面に `Hello World!` と出すことである。

画面に文字を出す一番手軽な方法は、**VGA テキストバッファ** を使うことである。
VGA テキストバッファは、画面に表示される文字が並んだメモリ領域で、物理アドレス `0xb8000` に置かれている。
ここに書き込んだ文字が、そのまま画面に表示される。
文字は1文字につき2バイトで、1バイト目が文字のコード、2バイト目が色を表す。
VGA テキストバッファの詳しい形は次の章で扱う。

`src/main.rs` は次のようになる。

`src/main.rs`

```rust
#![no_std] // 標準ライブラリをリンクしない
#![no_main] // Rust の通常のエントリポイント（main）を使わない

use core::panic::PanicInfo;

static HELLO: &[u8] = b"Hello World!";

/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // VGA テキストバッファは物理アドレス 0xb8000 にある
    let vga_buffer = 0xb8000 as *mut u8;

    for (i, &byte) in HELLO.iter().enumerate() {
        // 1 文字は 2 バイト（文字コードと色）。0xb は明るいシアン
        unsafe {
            *vga_buffer.offset(i as isize * 2) = byte;
            *vga_buffer.offset(i as isize * 2 + 1) = 0xb;
        }
    }

    loop {}
}

/// パニックしたときに呼ばれる。いまは何もせず止まる。
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
```

前の章からの変更は `_start` の中身とそのコメント、それに `HELLO` の追加である。
`b"Hello World!"` は **バイト文字列リテラル** で、文字列を `&[u8]` として表す。

`_start` では、まず整数 `0xb8000` を `*mut u8` の生ポインタに変換する。
次に `HELLO` の各バイトについて、`i * 2` 番目のバイトに文字のコードを、`i * 2 + 1` 番目のバイトに色 `0xb`（明るいシアン）を書き込む。

生ポインタの参照外しは、Rust のコンパイラが安全性を確かめられない操作なので、`unsafe` ブロックの中でしか書けない。
ここでは、`0xb8000` から始まる領域が書き込んでよいメモリであることを、書き手が知っているという前提で書いている。
インデックスを誤って VGA テキストバッファの外に書き込んでも、コンパイラは止めてくれない。
このように生ポインタを直接扱うのは Rust らしい書き方ではないので、次の章で安全なインターフェースに包む。

## ブートイメージを作る

カーネルの実行ファイルができても、それだけでは起動できない。
BIOS が読み込めるのはディスクの先頭のブートローダだけなので、ブートローダとカーネルを一つのディスクイメージにまとめる必要がある。

まず、`Cargo.toml` の依存に `bootloader` を加える。

`Cargo.toml`

```toml
[dependencies]
bootloader = "0.9"
```

`bootloader` は、BIOS から起動してロングモードに切り替え、カーネルを読み込んで `_start` を呼ぶブートローダである。
元記事のこの章は、`bootloader` の 0.9 系を前提にしている。
筆者の環境では 0.9.35 が入った。

次に、ブートローダとカーネルを組み合わせてディスクイメージを作るツール `bootimage` を入れる。

```console
$ cargo install bootimage
```

`bootimage` は、ブートローダをビルドするときに `llvm-tools-preview` を使う。
これは `rust-toolchain.toml` の `components` で入れてある。
筆者の環境では、`bootimage` の 0.10.5 が入った。

準備ができたら、プロジェクトのディレクトリで次を実行する。

```console
$ cargo bootimage
```

`cargo bootimage` は、カーネルをビルドし、続いて `bootloader` をビルドし、二つを結合して `target/x86_64-blog_os/debug/bootimage-blog_os.bin` というディスクイメージを作る。

このとき、次の警告が出る。

```console
warning: unused dependency bootloader
```

`bootloader` はカーネルのコードからは一度も使っておらず、`bootimage` がビルドのときに使うだけだからである。
警告が出るだけでビルドは成功するので、いまは気にしなくてよい。
第9章で、ブートローダが渡す情報をカーネルのコードから読むようになると、この警告は消える。

## QEMU で起動する

できたディスクイメージを、QEMU で起動する。
`bootimage` は、ディスクイメージを作って QEMU で起動するところまでを `bootimage runner` というコマンドで行える。
これを `cargo run` から呼ばれるようにしておく。

`.cargo/config.toml`

```toml
# ...
[target.'cfg(target_os = "none")']
# cargo run でブートイメージを作り、QEMU で起動する
runner = "bootimage runner"
```

`runner` は、`cargo run` がビルドした実行ファイルを起動するときに使うコマンドである。
`[target.'cfg(target_os = "none")']` の表に書いたので、`os` が `none` のターゲット（自作のターゲット）向けにビルドしたときだけ使われる。
Cargo はビルドした実行ファイルのパスを引数として渡し、`bootimage runner` はそれをブートローダと結合してディスクイメージを作り、QEMU を起動する。

ここまでで、`.cargo/config.toml` は次のようになった。

`.cargo/config.toml`

```toml
[unstable]
# JSON で書いた自作ターゲットを使えるようにする（最近の nightly では明示が必要）
json-target-spec = true
# core と compiler_builtins を自作ターゲット向けにビルドし直す
build-std = ["core", "compiler_builtins"]
# memcpy などのメモリ関数を compiler_builtins に用意させる
build-std-features = ["compiler-builtins-mem"]

[build]
target = "x86_64-blog_os.json"

[target.'cfg(target_os = "none")']
# cargo run でブートイメージを作り、QEMU で起動する
runner = "bootimage runner"
```

`cargo run` を実行すると、QEMU のウィンドウが開き、左上に明るいシアンの `Hello World!` が表示される。

```console
$ cargo run
```

![QEMU の画面の左上に明るいシアンで Hello World! と表示されている](images/ch02-hello-world.png)

筆者は Apple Silicon の macOS で、Homebrew で入れた `qemu-system-x86_64` を使っている。
カーネルはホストとは関係なく x86_64 向けにクロスコンパイルされ、QEMU が x86_64 の PC をまねて動かすので、ホストが x86_64 でなくても同じ画面になる。

## CI でビルドを確かめる

本書のリポジトリでは、カーネルがビルドできることを GitHub Actions でも確かめる。

`.github/workflows/kernel.yml`

```yaml
name: Kernel

on:
  pull_request:
    paths-ignore: ["docs/**", "README.md", "LICENSE-*"]
  push:
    branches: [main]
    paths-ignore: ["docs/**", "README.md", "LICENSE-*"]

permissions:
  contents: read

concurrency:
  group: kernel-${{ github.event.pull_request.number || github.ref }}
  cancel-in-progress: true

jobs:
  build:
    name: Build
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v7
      # rust-toolchain.toml の nightly と rust-src、llvm-tools-preview が入る
      - run: rustup show active-toolchain
      - run: cargo install bootimage --locked
      - run: cargo bootimage
```

プルリクエストと `main` への push のたびに、`cargo bootimage` でディスクイメージが作れるかを確かめる。
`paths-ignore` で、原稿（`docs/` 以下）や README、ライセンスだけの変更では走らないようにしている。
`concurrency` は、同じプルリクエストで新しい push があったときに、古い実行を取り消す設定である。

ツールチェーンを入れる手順は書いていない。
rustup は、`rust-toolchain.toml` のあるディレクトリでコマンドが実行されると、そこに書かれた nightly と部品を入れる。
`rustup show active-toolchain` は、どのツールチェーンが使われるかをログに残すために置いている。
QEMU での起動までは CI では行わず、ビルドだけを確かめている。

## 元記事との違い

- nightly への切り替えは、`rustup override set nightly` や中身が `nightly` だけの `rust-toolchain` ファイルではなく `rust-toolchain.toml` で行い、`rust-src` と `llvm-tools-preview` も `rustup component add` ではなくそこで入れた
- カーネルのビルドを GitHub Actions で確かめるワークフローを加えた

次の章では、`0xb8000` に直接書き込んでいた部分を、Rust の型で包んだ安全なインターフェースに置き換え、`println!` マクロで画面に文字を出せるようにする。
