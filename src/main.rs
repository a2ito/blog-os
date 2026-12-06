#![no_std] // 標準ライブラリをリンクしない
#![no_main] // Rust の通常のエントリポイント（main）を使わない
#![feature(custom_test_frameworks)]
#![test_runner(blog_os::test_runner)]
#![reexport_test_harness_main = "test_main"]

use blog_os::println;
use core::panic::PanicInfo;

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

#[test_case]
fn trivial_assertion() {
    assert_eq!(1, 1);
}
