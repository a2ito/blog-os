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

/// IDT を CPU に読み込ませる（lidt 命令）
pub fn init_idt() {
    IDT.load();
}

/// ブレークポイント例外（int3 命令）のハンドラ
extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    println!("EXCEPTION: BREAKPOINT\n{:#?}", stack_frame);
}

/// ダブルフォールトのハンドラ。ダブルフォールトからは復帰できないので戻らない
extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    _error_code: u64,
) -> ! {
    panic!("EXCEPTION: DOUBLE FAULT\n{:#?}", stack_frame);
}

#[test_case]
fn test_breakpoint_exception() {
    // ハンドラから戻ってきて、この後も実行が続けば成功
    x86_64::instructions::interrupts::int3();
}
