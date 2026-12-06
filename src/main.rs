#![no_std] // 標準ライブラリをリンクしない
#![no_main] // Rust の通常のエントリポイント（main）を使わない

use core::panic::PanicInfo;

/// リンカがエントリポイントとして探す関数。
/// 名前を変えられないよう `no_mangle` を付け、C の呼び出し規約で公開する。
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    loop {}
}

/// パニックしたときに呼ばれる。いまは何もせず止まる。
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
