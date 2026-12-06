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
