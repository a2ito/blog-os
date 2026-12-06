# CPU 例外

> 元記事：[CPU Exceptions](https://os.phil-opp.com/cpu-exceptions/)

カーネルの中で 0 による割り算をしたり、マップされていないアドレスを読んだりすると、CPU はその命令を実行できない。
このとき CPU は、実行中の処理を中断して、あらかじめ登録された関数に制御を移す。
この仕組みを **CPU 例外**（以下、例外）と呼ぶ。
いまのカーネルは例外を受け取る関数を一つも登録していないので、例外が起きると処理を続けられない。

この章では、例外を受け取る関数を登録する表を作り、例外の一つであるブレークポイント例外を受け取って、処理を再開できるところまで進める。

## x86_64 の例外

x86_64 には 20 種類ほどの例外がある。
この本でこれから出会う主なものは次のとおりである。

- **ページフォルト**：アクセスできないメモリを読み書きしたときに起きる。マップされていないページを読んだ、読み取り専用のページに書いた、などである
- **無効オペコード**（invalid opcode）：CPU が知らない命令を実行しようとしたときに起きる。CPU が対応していない拡張命令を使った場合などである
- **一般保護例外**（general protection fault）：さまざまな保護の違反で起きる。特権のいる命令をユーザーモードで実行した、などである
- **ダブルフォールト**：例外を処理しようとしている最中に別の例外が起きたときに起きる。次の章で扱う
- **トリプルフォールト**：ダブルフォールトを処理しようとしている最中にさらに例外が起きたときに起きる。これは関数で受け取ることができず、多くの機械では CPU がリセットされる（PC が再起動する）

例外ごとに番号が決まっていて、たとえばブレークポイント例外は 3 番、ダブルフォールトは 8 番、ページフォルトは 14 番である。

## 割り込み記述子表

例外が起きたときに呼ぶ関数（**例外ハンドラ**）は、**割り込み記述子表**（Interrupt Descriptor Table、**IDT**）という表で CPU に教える。
IDT は例外の番号を添字とする配列で、各要素（エントリ）は 16 バイトある。
エントリには主に次のものが入る。

- ハンドラの関数のアドレス
- ハンドラを実行するときのコードセグメント（次の章で扱う GDT の中の位置）
- エントリが有効かどうか、ハンドラの実行中に割り込みを禁止するか、などの設定
- ハンドラを実行するときに切り替えるスタックの番号（次の章で使う）

例外が起きると、CPU は概ね次の順に動く。

1. いくつかのレジスタ（命令ポインタや RFLAGS など）をスタックに積む
2. IDT から、起きた例外の番号のエントリを読む
3. エントリが有効でなければ、別の例外を起こす[^not-present]
4. エントリの指すハンドラにジャンプする

IDT をメモリのどこに置くかは、`lidt` という命令で CPU に伝える。

### x86_64 クレートの InterruptDescriptorTable

IDT のエントリのビットの並びを自分で組み立ててもよいが、第4章で入れた x86_64 クレートに `InterruptDescriptorTable` という型が用意されている。
この型は、例外ごとに名前の付いたフィールド（`breakpoint`、`double_fault`、`page_fault` など）を持ち、それぞれに `set_handler_fn` でハンドラを登録できる。
フィールドの型は例外ごとに違い、ハンドラとして登録できる関数のシグネチャもそれに合わせて決まっている。
エラーコードを積む例外のハンドラにエラーコードの引数を忘れる、といった誤りはコンパイル時に見つかる。

## 例外ハンドラの呼び出し規約

例外ハンドラは普通の関数としては書けない。
その理由は、関数の **呼び出し規約**（引数や戻り値の渡し方、どのレジスタを誰が保存するかの約束）にある。

x86_64 で C の関数を呼ぶときの規約（System V ABI）では、レジスタは二種類に分かれる。

- **呼び出された側が保存するレジスタ**（callee-saved）：関数から戻るときに、呼ばれたときと同じ値に戻っていなければならない。`rbp`、`rbx`、`r12` から `r15` など
- **呼び出した側が保存するレジスタ**（caller-saved）：関数が自由に書き換えてよい。呼び出した側は、呼び出しの後も値が要るなら自分で保存しておく。`rax`、`rcx`、`rdx`、`rsi`、`rdi`、`r8` から `r11` など

普通の関数呼び出しなら、呼び出す側のコンパイラは呼び出しの位置を知っているので、caller-saved のレジスタをその前に保存できる。
ところが例外は、どの命令の途中でも起きうる。
例外が起きた時点の処理は、まさか関数が呼ばれるとは思っていないので、caller-saved のレジスタを保存していない。
ハンドラが caller-saved のレジスタを書き換えたまま戻ると、中断していた処理のレジスタの値が壊れる。
そのため、例外ハンドラは自分が使うレジスタをすべて保存して、戻る前に元に戻さなければならない。

戻り方も普通の関数とは違う。
例外のとき CPU はスタックに次のものを積み、これを **割り込みスタックフレーム** と呼ぶ。

- スタックセグメント（SS）とスタックポインタ（RSP）。例外が起きた時点の値
- RFLAGS（CPU の状態を表すフラグ）
- コードセグメント（CS）と命令ポインタ（RIP）。例外が起きた時点の値で、戻る先になる
- 例外によっては、原因を表すエラーコード

CPU はこのとき、スタックポインタを 16 バイト境界にそろえてから積む。
ハンドラから戻るときは、普通の `ret` 命令ではなく、これらを取り戻す `iretq` 命令を使う。

Rust には、こうした事情をまとめて引き受ける呼び出し規約 `extern "x86-interrupt"` がある。
この規約で書いた関数は、使うレジスタを保存して戻し、割り込みスタックフレームを引数として受け取り、`iretq` で戻るようにコンパイルされる。
ただし nightly にしか無い機能なので、`src/lib.rs` の先頭で有効にする。

`src/lib.rs`

```rust
#![no_std]
#![cfg_attr(test, no_main)]
#![feature(custom_test_frameworks)]
#![feature(abi_x86_interrupt)]
#![test_runner(crate::test_runner)]
#![reexport_test_harness_main = "test_main"]

pub mod interrupts;
pub mod serial;
pub mod vga_buffer;
```

あわせて、この章で作る `interrupts` モジュールを足している。

## ブレークポイント例外のハンドラを登録する

最初に扱うのは **ブレークポイント例外** である。
`int3` という 1 バイトの命令を実行すると起きる例外で、デバッガがブレークポイントを置くのに使う。
デバッガは、止めたい位置の命令を一時的に `int3` に書き換え、例外のハンドラで制御を受け取る。
プログラムの誤りで起きる例外ではないので、ハンドラから戻れば `int3` の次の命令から処理を続けられる。
ハンドラの動作を確かめる最初の題材に向いている。

`src/interrupts.rs` を作り、IDT とハンドラを書く。

`src/interrupts.rs`

```rust
use crate::println;
use lazy_static::lazy_static;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

lazy_static! {
    /// 割り込み記述子表（IDT）。CPU はここから例外ごとのハンドラを探す。
    /// CPU が使い続けるので 'static でなければならない。
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        idt.breakpoint.set_handler_fn(breakpoint_handler);
        idt
    };
}

/// IDT を CPU に読み込ませる（lidt 命令）
pub fn init_idt() {
    IDT.load();
}

/// ブレークポイント例外（int3 命令）のハンドラ
extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    println!("EXCEPTION: BREAKPOINT\n{:#?}", stack_frame);
}
```

ハンドラ `breakpoint_handler` は、割り込みスタックフレームを `InterruptStackFrame` として受け取り、例外の名前と一緒に画面に出す。
ブレークポイント例外はエラーコードを積まないので、引数はこれだけである。

### IDT が 'static でなければならない理由

`IDT.load()` は `lidt` 命令で IDT のアドレスを CPU に渡す。
CPU はその後、例外が起きるたびにこのアドレスの表を読む。
IDT を関数のローカル変数にすると、関数から戻った後でその領域が別の用途に再利用され、CPU は壊れた表を読むことになる。
そのため、IDT はプログラムが動いている間ずっと同じ場所にある `'static` な値でなければならない。
x86_64 クレートの `load` も、`&'static self` を受け取ることでこれを型で求めている。

では普通の `static` にすればよいかというと、ハンドラを登録するには IDT を書き換える必要がある。
`static mut` にすれば書き換えられるが、読み書きのたびに `unsafe` が要る。
第3章の `WRITER` と同じく `lazy_static` を使えば、初めて参照したときに一度だけ初期化のブロックが実行され、以後は読み取り専用の `'static` な値として使える。

### 初期化の関数

これから GDT など、起動時に設定するものが増えていく。
それらをまとめて呼ぶ `init` 関数をライブラリに用意する。

`src/lib.rs`

```rust
/// カーネルの初期化。いまは IDT を読み込むだけ
pub fn init() {
    interrupts::init_idt();
}
```

`src/main.rs` の `_start` から `init` を呼び、その後で `int3` 命令を実行してブレークポイント例外を起こす。

`src/main.rs`

```rust
/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");

    blog_os::init();

    // ブレークポイント例外を起こす
    x86_64::instructions::interrupts::int3();

    println!("It did not crash!");

    #[cfg(test)]
    test_main();

    loop {}
}
```

`x86_64::instructions::interrupts::int3` は、`int3` 命令を一つ実行するだけの関数である。

## 動かす

`cargo run` で起動すると、次の画面になった。

![ブレークポイント例外のハンドラが割り込みスタックフレームを表示した後、"It did not crash!" が表示されている](images/ch05-breakpoint.png)

`EXCEPTION: BREAKPOINT` の後に、割り込みスタックフレームの中身が出ている。

- `instruction_pointer`：ハンドラから戻る先の命令のアドレス。`int3` は 1 バイトの命令なので、`int3` の直後を指す
- `code_segment`：例外が起きたときのコードセグメント
- `cpu_flags`：RFLAGS の値
- `stack_pointer`：例外が起きたときのスタックポインタ
- `stack_segment`：例外が起きたときのスタックセグメント

その後に `It did not crash!` が出ていることから、ハンドラから戻った後、`int3` の次の行から処理が続いたことが分かる。

表示は元記事の画面と少し違う。
元記事の画面では、構造体の名前が `ExceptionStackFrame` で、`code_segment` は `8`、`cpu_flags` は `0x216` のように数値だけで表示されている。
筆者の環境（x86_64 0.15）では、構造体の名前は `InterruptStackFrame` で、`code_segment` と `stack_segment` が `SegmentSelector { index: 1, rpl: Ring0 }` のように、`cpu_flags` が `RFlags(PARITY_FLAG | 0x2)` のように、それぞれの意味が分かる型で表示される。
元記事の本文のコードも x86_64 0.15 系の `InterruptStackFrame` を使っているので、画面のほうが古い版のクレートで撮られたものなのだろう。

## テストを足す

ブレークポイント例外から戻れることを、第4章の仕組みでテストにしておく。

`src/interrupts.rs`

```rust
#[test_case]
fn test_breakpoint_exception() {
    // ハンドラから戻ってきて、この後も実行が続けば成功
    x86_64::instructions::interrupts::int3();
}
```

ハンドラが無かったり正しく戻らなかったりすれば、処理はテストランナーに戻ってこない。
テストランナーが `exit_qemu(QemuExitCode::Success)` まで進まないので、QEMU は終了コード 33 では終わらず、テストは失敗として扱われる（ハングした場合は `test-timeout` の 300 秒で打ち切られる）。
筆者は、この失敗のしかたを実際には確かめていない。

このテストは `cargo test --lib` で動くライブラリのテストなので、ライブラリのテスト用の `_start` でも `init` を呼んで IDT を読み込む必要がある。

`src/lib.rs`

```rust
/// `cargo test --lib` のエントリポイント
#[cfg(test)]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    init();
    test_main();
    loop {}
}
```

`cargo test` を実行すると、ライブラリの 4 件（第4章の VGA の 3 件とこのテスト）、`src/main.rs` の 1 件、結合テスト `basic_boot` と `should_panic` の各 1 件がすべて `[ok]` になった。

## 元記事との違い

- 割り込みスタックフレームの Debug 表示が元記事の画面と異なる。元記事の画面は `ExceptionStackFrame` で `code_segment` や `cpu_flags` を数値で表示しているが、この本のコードでは `InterruptStackFrame` として、`code_segment` と `stack_segment` は `SegmentSelector`、`cpu_flags` は `RFlags` で表示される（コードは元記事と同じ）

次の章では、例外の処理中にさらに例外が起きる **ダブルフォールト** を扱う。
ハンドラを登録していない例外が起きたときや、スタックが溢れたときにも、カーネルが黙ってリセットされず、原因を表示して止まれるようにする。

[^not-present]: 元記事はここで「ダブルフォールトを起こす」と書いている。Intel のマニュアルでは、有効でない（present ビットが 0 の）エントリを参照すると、まずセグメント不在例外（11 番）が起きる。そのハンドラも無ければ、次の章で扱うダブルフォールトに行き着く。
