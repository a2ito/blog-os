use linked_list_allocator::LockedHeap;
use x86_64::{
    VirtAddr,
    structures::paging::{
        FrameAllocator, Mapper, Page, PageTableFlags, Size4KiB, mapper::MapToError,
    },
};

/// ヒープ領域の先頭の仮想アドレス。ほかの用途と重ならず、見分けやすい値にしておく
pub const HEAP_START: usize = 0x_4444_4444_0000;
/// ヒープ領域の大きさ（100 KiB）
pub const HEAP_SIZE: usize = 100 * 1024;

/// `alloc` クレート（Box、Vec など）が使うグローバルアロケータ
#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();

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
        ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
    }

    Ok(())
}
