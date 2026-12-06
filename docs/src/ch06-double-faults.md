# ダブルフォールト

> 元記事：[Double Faults](https://os.phil-opp.com/double-fault-exceptions/)

前の章で、ブレークポイント例外のハンドラを登録した。
しかし、IDT にハンドラを登録していない例外はまだたくさんある。
そうした例外が起きたときや、例外を処理する途中でさらに例外が起きたとき、CPU は **ダブルフォールト** という例外を起こす。

この章では、ダブルフォールトのハンドラを登録し、カーネルのスタックが溢れたときでもそのハンドラが確実に動くようにする。
そのために、例外のときに別のスタックに切り替える仕組みを用意する。

## ダブルフォールトはいつ起きるか

ダブルフォールトは 8 番の例外で、名前から想像されるような「例外が二回起きたら必ず起きる」ものではない。
CPU は、一つ目の例外のハンドラを呼び出そうとしている最中に二つ目の例外が起きたとき、その組み合わせによってダブルフォールトを起こす。
Intel のマニュアルが定める組み合わせのうち、主なものは次のとおりである。

| 一つ目の例外 | 二つ目の例外 |
| --- | --- |
| 0 による除算、無効 TSS、セグメント不在、スタックセグメントフォルト、一般保護例外 | 左の列のいずれか |
| ページフォルト | ページフォルト、または上の行の左の列のいずれか |

この表に無い組み合わせでは、二つ目の例外が普通に処理される。
たとえば、0 による除算のハンドラを呼び出そうとしている最中にページフォルトが起きても、ダブルフォールトにはならず、ページフォルトとして処理される。

ハンドラを登録していない例外が起きたときも、この表に沿ってダブルフォールトに行き着く。
ハンドラの無い例外が起きると、CPU は IDT の有効でないエントリ（中身が 0 のエントリ）を読んだことになり、別の例外を起こす[^np]。
その例外のハンドラも無ければ、表の 1 行目の組み合わせに当てはまってダブルフォールトになる。

ダブルフォールトのハンドラも呼べなければ、**トリプルフォールト** になる。
トリプルフォールトはハンドラで受け取れず、元記事によれば、QEMU を含む多くの環境で CPU がリセットされる。
いまのカーネルは IDT にダブルフォールトのハンドラが無いので、こうした例外が起きると、原因が何も表示されないまま再起動することになる。
筆者は、ハンドラが無い状態でトリプルフォールトが起きる様子は確かめていない。

## ダブルフォールトのハンドラ

まず、ダブルフォールトのハンドラを IDT に登録する。

`src/interrupts.rs`

```rust
/// ダブルフォールトのハンドラ。ダブルフォールトからは復帰できないので戻らない
extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    _error_code: u64,
) -> ! {
    panic!("EXCEPTION: DOUBLE FAULT\n{:#?}", stack_frame);
}
```

ダブルフォールトでは、CPU はエラーコードを積む。
ただしその値は常に 0 と決まっているので、使わない。
また、ダブルフォールトから戻って処理を続けることはできないので、戻り値の型を `!` にしている。
x86_64 クレートの `double_fault` フィールドは、この形のシグネチャの関数しか受け付けない。

ハンドラの中では `panic!` を呼ぶ。
パニックハンドラが、例外の名前と割り込みスタックフレームを画面に出して止まる。

これを `idt.double_fault` に登録すれば、ハンドラの無い例外は捕まえられるようになる。
しかし、それだけでは捕まえられないダブルフォールトがある。
スタックが溢れたときである。

## スタックが溢れたとき

カーネルの関数呼び出しが深くなりすぎると、スタックが用意された領域を越えて伸びる。
ブートローダは、カーネルのスタックの下（低いアドレスの側）に、どこにもマップしていないページを一つ置いている。
このページを **ガードページ** と呼ぶ。
スタックがガードページまで伸びると、マップされていないアドレスに書こうとしてページフォルトが起き、スタックの下にある別のデータを黙って壊すことは避けられる。

問題は、その後である。
例外が起きると、CPU はハンドラを呼ぶ前に割り込みスタックフレームをスタックに積む。
ところが、スタックポインタはガードページを指したままなので、積もうとした時点で再びページフォルトが起きる。
ページフォルトの処理中のページフォルトなので、表の 2 行目に当てはまってダブルフォールトになる。
そしてダブルフォールトのハンドラを呼ぶときも、CPU は同じスタックに割り込みスタックフレームを積もうとする。
元記事によれば、ここでも例外が起き、トリプルフォールトになる。

つまり、ダブルフォールトのハンドラを登録しても、例外が起きた時点のスタックをそのまま使う限り、スタックの溢れたときには呼べない。
ダブルフォールトのときだけは、壊れていないことが分かっている別のスタックに切り替えてからハンドラを呼ぶ必要がある。

## 割り込みスタックテーブル

x86_64 には、例外のときに CPU がスタックを切り替える仕組みがある。
切り替え先のスタックの候補を 7 個まで並べた表を **割り込みスタックテーブル**（Interrupt Stack Table、**IST**）と呼ぶ。
IDT の各エントリには、IST の何番目のスタックを使うかを指定できる。
指定のあるエントリのハンドラを呼ぶとき、CPU は割り込みスタックフレームを積む前に、スタックポインタを IST のその番目のアドレスに切り替える。
切り替えは CPU が行うので、スタックが溢れていても関係なく働く。

IST は、**タスク状態セグメント**（Task State Segment、**TSS**）という構造体の中にある。
TSS は、もともと 32 ビットのモードで、実行中のタスクのレジスタなどを保存してハードウェアでタスクを切り替えるためのものだった。
64 ビットのモードではその役目は無くなり、次の三つを持つだけの構造体になっている。

- **特権スタックテーブル**：ユーザーモードからカーネルモードに移るときに切り替えるスタック
- **割り込みスタックテーブル**：上で説明した IST
- **I/O 許可ビットマップの位置**：ユーザーモードから使ってよい I/O ポートの表の位置

この本では、ユーザーモードのプログラムは作らないので、使うのは IST だけである。

### TSS を作る

`src/gdt.rs` を作り、TSS を用意する。

`src/gdt.rs`

```rust
use lazy_static::lazy_static;
use x86_64::VirtAddr;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;

/// ダブルフォールトのときに切り替える割り込みスタックの、IST の中での番号
pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;

lazy_static! {
    /// タスク状態セグメント（TSS）。64 ビットモードでは、割り込み時に使うスタックの表（IST）を持つ
    static ref TSS: TaskStateSegment = {
        let mut tss = TaskStateSegment::new();
        tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = {
            const STACK_SIZE: usize = 4096 * 5;
            // まだメモリ管理が無いので、static mut の配列をスタックとして使う
            static mut STACK: [u8; STACK_SIZE] = [0; STACK_SIZE];

            let stack_start = VirtAddr::from_ptr(&raw const STACK);
            // スタックは高いアドレスから低いアドレスへ伸びるので、末尾を渡す
            stack_start + STACK_SIZE as u64
        };
        tss
    };
}
```

IST の 0 番目に、ダブルフォールト用のスタックのアドレスを入れる。

スタックとして使う領域を確保するには、本来はメモリを割り当ててページをマップする必要がある。
まだその仕組みが無いので、20 KiB（4096 × 5 バイト）の `static mut` の配列をスタックの代わりにする。
`static` ではなく `static mut` にしているのは、スタックは書き込まれる領域だからである。
読み取り専用の `static` にすると、コンパイラが読み取り専用のページに置くかもしれない。
なお、このスタックの下にはガードページが無いので、ダブルフォールトのハンドラの中でスタックが溢れると、配列の下にあるデータを壊してしまう。
いまのハンドラはパニックのメッセージを出すだけなので、20 KiB で足りると見ている。

IST に入れるのは、スタックの先頭ではなく末尾のアドレスである。
x86 のスタックは、高いアドレスから低いアドレスに向かって伸びるからである。

#### static mut のアドレスを生ポインタで取る

配列のアドレスは、`static mut` への参照を作らずに取る。
edition 2024 では、`static mut` への参照を作るとリント `static_mut_refs` に引っかかる。
`static mut` は他の場所からいつでも書き換えられるので、参照を作った時点で、Rust の参照が前提とする「参照している間は他から書き換えられない」という約束を破る恐れがあるからである。

ここで欲しいのはアドレスだけで、参照は要らない。
そこで、`&raw const STACK` で参照を経由せずに生ポインタを作り、`VirtAddr::from_ptr` でアドレスに変える。
生ポインタを作るだけなら読み書きは起きないので、`unsafe` も要らない。

### GDT に TSS を登録する

TSS を CPU に教えるには、**グローバル記述子表**（Global Descriptor Table、**GDT**）を経由する。
GDT は、x86 のメモリの **セグメンテーション** のための表である。
セグメンテーションは、ページングが広まる前に、プログラムごとのメモリの範囲を分けるのに使われていた仕組みで、64 ビットのモードではほとんど使われない。
それでも GDT は、カーネルモードとユーザーモードの切り替えと、TSS の読み込みのために残っている。
CPU に TSS を読み込ませる命令は、TSS のアドレスではなく、GDT の中で TSS を指すエントリの位置（**セグメントセレクタ**）を受け取る。

`src/gdt.rs`

```rust
struct Selectors {
    code_selector: SegmentSelector,
    tss_selector: SegmentSelector,
}

lazy_static! {
    /// グローバル記述子表（GDT）。カーネルのコードセグメントと TSS を登録する
    static ref GDT: (GlobalDescriptorTable, Selectors) = {
        let mut gdt = GlobalDescriptorTable::new();
        let code_selector = gdt.append(Descriptor::kernel_code_segment());
        let tss_selector = gdt.append(Descriptor::tss_segment(&TSS));
        (gdt, Selectors { code_selector, tss_selector })
    };
}
```

GDT には、カーネルのコードセグメントと TSS の二つを登録する。
`append` はエントリを足し、そのエントリを指すセグメントセレクタを返す。

コードセグメントも登録しているのは、GDT を自分のものに入れ替えるからである。
いまの CPU は、ブートローダが用意した GDT と、その中のコードセグメントを使っている。
GDT を入れ替えた後もコードセグメントのレジスタ（CS）が古い GDT の位置を指したままだと、ずれたエントリを読むことになる。
そこで、新しい GDT にもコードセグメントを登録し、CS をそれに合わせて設定し直す。

IDT と同じく、GDT も CPU が使い続けるので `'static` でなければならず、`lazy_static` で作る。
セグメントセレクタは後で使うので、GDT と組にして持っておく。

### GDT と TSS を読み込む

`src/gdt.rs`

```rust
/// GDT を読み込み、コードセグメントと TSS をそれに合わせて設定し直す
pub fn init() {
    use x86_64::instructions::segmentation::{CS, Segment};
    use x86_64::instructions::tables::load_tss;

    GDT.0.load();
    unsafe {
        CS::set_reg(GDT.1.code_selector);
        load_tss(GDT.1.tss_selector);
    }
}
```

`GDT.0.load()` は `lgdt` 命令で GDT を CPU に読み込ませる。
続いて `CS::set_reg` で CS を新しいコードセグメントに設定し、`load_tss` で TSS を読み込む（`ltr` 命令）。
どちらも、誤ったセレクタを渡すとメモリ安全性が壊れうるので `unsafe` である。

`CS::set_reg` は `Segment` トレイトのメソッドなので、トレイトを `use` しておかないと呼べない。

### ダブルフォールトのハンドラに IST を指定する

最後に、IDT のダブルフォールトのエントリで、IST の 0 番目のスタックを使うよう指定する。

`src/interrupts.rs`

```rust
use crate::gdt;
use crate::println;
use lazy_static::lazy_static;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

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
        idt
    };
}
```

`set_stack_index` が `unsafe` なのは、渡した番号の IST に有効なスタックが入っていること、そのスタックを他の例外と共有していないことを、呼び出す側が保証しなければならないからである。

`init` では、IDT より先に GDT と TSS を読み込む。
x86_64 クレートの `set_handler_fn` は、その時点のコードセグメントのセレクタを IDT のエントリに書き込む。
IDT は `init_idt` で初めて使われたときに作られるので、先に新しい GDT に切り替えておかないと、古いセレクタがエントリに入ってしまう。

`src/lib.rs`

```rust
pub mod gdt;
pub mod interrupts;
pub mod serial;
pub mod vga_buffer;

use core::panic::PanicInfo;

/// カーネルの初期化。GDT と IDT を読み込む
pub fn init() {
    gdt::init();
    interrupts::init_idt();
}
```

## スタックを溢れさせて確かめる

ここまでの変更が働くかを、わざとスタックを溢れさせて確かめた。
`src/main.rs` の `_start` で、`blog_os::init()` の後に、自分自身を呼び続ける関数を呼ぶ。
試すためだけのコードなので、ブランチには残していない。
次は元記事と同じ形の再帰である。

```rust
fn stack_overflow() {
    stack_overflow(); // 呼ぶたびに戻りアドレスがスタックに積まれる
}

// _start の中で、blog_os::init() の後に
stack_overflow();
```

起動すると、次の画面になった。

![スタックを溢れさせると、ダブルフォールトのハンドラのパニックのメッセージと割り込みスタックフレームが表示される](images/ch06-double-fault.png)

`panicked at src/interrupts.rs:38:5:` は、`double_fault_handler` の中の `panic!` の位置である。
ダブルフォールトのハンドラが呼ばれ、IST のスタックの上でパニックのメッセージを出せたことが分かる。

割り込みスタックフレームの `stack_pointer` は `0x10000002000` になっている。
これは例外が起きた時点のスタックポインタで、ページの境界（4096 の倍数）にちょうど乗っている。
スタックがこの境界を越えて下のガードページに入ろうとしたところでページフォルトが起きた、と読める。
いまの IDT にはページフォルトのハンドラが無いので、ページフォルトがそのままダブルフォールトに行き着き、IST のスタックに切り替えて `double_fault_handler` が呼ばれた。

確かめた後、再帰の呼び出しは消した。
あわせて、前の章で入れた `int3` の呼び出しも `_start` から外している。

`src/main.rs`

```rust
/// ブートローダから呼ばれるエントリポイント
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("Hello World{}", "!");

    blog_os::init();

    println!("It did not crash!");

    #[cfg(test)]
    test_main();

    loop {}
}
```

## スタックの溢れをテストにする

いまの動作が後の変更で壊れないよう、結合テスト `tests/stack_overflow.rs` にしておく。
ダブルフォールトが起きた時点で成功とするテストなので、第4章の `should_panic` と同じく、テストランナーを使わない。

`Cargo.toml`

```toml
[[test]]
name = "stack_overflow"
harness = false
```

`tests/stack_overflow.rs`

```rust
//! スタックオーバーフローが、トリプルフォールト（再起動）ではなく
//! ダブルフォールトのハンドラで捕まることを確かめる

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

use blog_os::{QemuExitCode, exit_qemu, serial_print, serial_println};
use core::panic::PanicInfo;
use lazy_static::lazy_static;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    serial_print!("stack_overflow::stack_overflow...\t");

    blog_os::gdt::init();
    init_test_idt();

    stack_overflow();

    panic!("Execution continued after stack overflow");
}

#[allow(unconditional_recursion)]
fn stack_overflow() {
    stack_overflow(); // 呼ぶたびに戻りアドレスがスタックに積まれる
    // 末尾呼び出しの最適化でループに変えられないよう、呼び出しの後に処理を置く
    volatile::Volatile::new(0).read();
}
```

`_start` では、`blog_os::init` ではなく `blog_os::gdt::init` だけを呼び、IDT はこのテスト専用のものを読み込む。
ライブラリの IDT のダブルフォールトのハンドラはパニックするので、そのまま使うとテストの失敗と区別できないからである。

`stack_overflow` は、終わらない再帰を書くと出るコンパイラの警告 `unconditional_recursion` を `#[allow]` で止めている。
再帰の後に置いた `volatile::Volatile::new(0).read()` は、何もしない読み出しに見えるが、意味がある。
関数の最後の処理が自分自身の呼び出しだけだと、コンパイラはそれを **末尾呼び出し** とみなし、ループに変えてしまうことがある。
ループになればスタックは伸びず、テストは終わらない。
volatile の読み出しはコンパイラが消せないので、再帰の後に処理が残り、本当に再帰し続ける。
`Volatile` は、第3章で VGA テキストバッファに使った `volatile` クレートのものである。

テスト専用の IDT とハンドラは次のとおりである。

`tests/stack_overflow.rs`

```rust
lazy_static! {
    /// このテスト専用の IDT。ダブルフォールトのハンドラで QEMU を成功として終了させる
    static ref TEST_IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        unsafe {
            idt.double_fault
                .set_handler_fn(test_double_fault_handler)
                .set_stack_index(blog_os::gdt::DOUBLE_FAULT_IST_INDEX);
        }
        idt
    };
}

pub fn init_test_idt() {
    TEST_IDT.load();
}

extern "x86-interrupt" fn test_double_fault_handler(
    _stack_frame: InterruptStackFrame,
    _error_code: u64,
) -> ! {
    serial_println!("[ok]");
    exit_qemu(QemuExitCode::Success);
    loop {}
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    blog_os::test_panic_handler(info)
}
```

ダブルフォールトのハンドラが呼ばれれば `[ok]` を出して成功として終了する。
このテストは `extern "x86-interrupt"` のハンドラを自分で持つので、ファイルの先頭で `abi_x86_interrupt` を有効にしている。
また、`DOUBLE_FAULT_IST_INDEX` と `gdt::init` を使うために、`gdt` モジュールを `pub mod` で公開している。

`cargo test` を実行すると、ライブラリの 4 件、`src/main.rs` の 1 件、`basic_boot`、`should_panic`、`stack_overflow` の各 1 件がすべて `[ok]` になった。

次の章では、例外とは別の種類の割り込み、つまりタイマーやキーボードといった CPU の外の機器から届く **ハードウェア割り込み** を受け取れるようにする。

[^np]: 元記事は、このとき一般保護例外が起きると説明している。Intel のマニュアルでは、有効でないエントリを参照したときに起きるのはセグメント不在例外（11 番）である。どちらも表の 1 行目にあるので、ダブルフォールトに行き着くという結論は変わらない。
