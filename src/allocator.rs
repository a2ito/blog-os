use fixed_size_block::FixedSizeBlockAllocator;
use x86_64::{
    VirtAddr,
    structures::paging::{
        FrameAllocator, Mapper, Page, PageTableFlags, Size4KiB, mapper::MapToError,
    },
};

pub mod bump;
pub mod fixed_size_block;
pub mod linked_list;

/// ヒープ領域の先頭の仮想アドレス。ほかの用途と重ならず、見分けやすい値にしておく
pub const HEAP_START: usize = 0x_4444_4444_0000;
/// ヒープ領域の大きさ（100 KiB）
pub const HEAP_SIZE: usize = 100 * 1024;

/// `alloc` クレート（Box、Vec など）が使うグローバルアロケータ
#[global_allocator]
static ALLOCATOR: Locked<FixedSizeBlockAllocator> = Locked::new(FixedSizeBlockAllocator::new());

/// ヒープ領域のページを物理フレームにマップし、アロケータに渡す
pub fn init_heap(
    mapper: &mut impl Mapper<Size4KiB>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) -> Result<(), MapToError<Size4KiB>> {
    let page_range = {
        let heap_start = VirtAddr::new(HEAP_START as u64);
        let heap_end = heap_start + HEAP_SIZE as u64 - 1u64;
        let heap_start_page = Page::containing_address(heap_start);
        let heap_end_page = Page::containing_address(heap_end);
        Page::range_inclusive(heap_start_page, heap_end_page)
    };

    for page in page_range {
        let frame = frame_allocator
            .allocate_frame()
            .ok_or(MapToError::FrameAllocationFailed)?;
        let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE;
        unsafe { mapper.map_to(page, frame, flags, frame_allocator)?.flush() };
    }

    unsafe {
        ALLOCATOR.lock().init(HEAP_START, HEAP_SIZE);
    }

    Ok(())
}

/// spin::Mutex で包んだ型。GlobalAlloc のメソッドは &self しか受け取らないので、
/// 中身を書き換えるにはロックが要る。外部クレートの型に外部のトレイト（GlobalAlloc）を
/// 実装することはできないため、自分の型として包む
pub struct Locked<A> {
    inner: spin::Mutex<A>,
}

impl<A> Locked<A> {
    pub const fn new(inner: A) -> Self {
        Locked {
            inner: spin::Mutex::new(inner),
        }
    }

    pub fn lock(&self) -> spin::MutexGuard<'_, A> {
        self.inner.lock()
    }
}

/// `addr` を `align` の倍数に切り上げる。`align` は 2 のべき乗でなければならない
fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}
