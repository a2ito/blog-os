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
