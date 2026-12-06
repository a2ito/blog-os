use crate::gdt;
use crate::{print, println};
use lazy_static::lazy_static;
use pic8259::ChainedPics;
use crate::hlt_loop;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

/// 主 PIC の割り込みを IDT の 32 番から始める。0〜31 は CPU 例外が使っている
pub const PIC_1_OFFSET: u8 = 32;
/// 従 PIC はその次の 8 個（40〜47 番）
pub const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;

/// 主従 2 つの 8259 PIC
pub static PICS: spin::Mutex<ChainedPics> =
    spin::Mutex::new(unsafe { ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET) });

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

lazy_static! {
    /// 割り込み記述子表（IDT）。CPU はここから例外ごとのハンドラを探す。
    /// CPU が使い続けるので 'static でなければならない。
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        idt.breakpoint.set_handler_fn(breakpoint_handler);
        idt.page_fault.set_handler_fn(page_fault_handler);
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

/// IDT を CPU に読み込ませる（lidt 命令）
pub fn init_idt() {
    IDT.load();
}

/// ブレークポイント例外（int3 命令）のハンドラ
extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    println!("EXCEPTION: BREAKPOINT\n{:#?}", stack_frame);
}

/// ページフォルトのハンドラ。原因になったアドレスとエラーコードを出して止まる
extern "x86-interrupt" fn page_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    use x86_64::registers::control::Cr2;

    println!("EXCEPTION: PAGE FAULT");
    // CR2 レジスタには、ページフォルトを起こした仮想アドレスが入っている
    println!("Accessed Address: {:?}", Cr2::read());
    println!("Error Code: {:?}", error_code);
    println!("{:#?}", stack_frame);
    hlt_loop();
}

/// ダブルフォールトのハンドラ。ダブルフォールトからは復帰できないので戻らない
extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    _error_code: u64,
) -> ! {
    panic!("EXCEPTION: DOUBLE FAULT\n{:#?}", stack_frame);
}

/// タイマー割り込み。いまは点を打つだけ
extern "x86-interrupt" fn timer_interrupt_handler(_stack_frame: InterruptStackFrame) {
    print!(".");

    // 割り込みの処理が終わったことを PIC に伝える（EOI）。伝えないと次の割り込みが来ない
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Timer.as_u8());
    }
}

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

#[test_case]
fn test_breakpoint_exception() {
    // ハンドラから戻ってきて、この後も実行が続けば成功
    x86_64::instructions::interrupts::int3();
}
