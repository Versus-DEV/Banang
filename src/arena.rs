use std::collections::HashMap;

pub const MAX_CELLS: usize = 8_000_000;
const MAX_VIEWS: usize = 2_000_000;

#[repr(C)]
pub struct ArrView {
    pub len: i64,
    pub data: *const u64,
}

struct Block {
    ptr: *mut u64,
    used: usize,
    cap: usize,
}

impl Drop for Block {
    fn drop(&mut self) {
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.ptr, self.cap))) }
    }
}

#[derive(Default)]
pub struct Arena {
    blocks: Vec<Block>,
    views: Vec<Box<ArrView>>,
    by_data: HashMap<usize, usize>,
    cells: usize,
}

impl Arena {
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.views.clear();
        self.by_data.clear();
        self.cells = 0;
    }

    fn block(&mut self, used: usize, cap: usize) -> Option<*mut u64> {
        if cap > MAX_CELLS - self.cells {
            return None;
        }
        self.cells += cap;
        let ptr = Box::into_raw(vec![0u64; cap].into_boxed_slice()) as *mut u64;
        self.by_data.insert(ptr as usize, self.blocks.len());
        self.blocks.push(Block { ptr, used, cap });
        Some(ptr)
    }

    fn view(&mut self, len: usize, data: *const u64) -> *const ArrView {
        if self.views.len() >= MAX_VIEWS {
            return std::ptr::null();
        }
        self.views.push(Box::new(ArrView { len: len as i64, data }));
        self.views.last().map_or(std::ptr::null(), |v| &**v as *const ArrView)
    }

    pub fn alloc(&mut self, len: usize) -> *const ArrView {
        match self.block(len, len.max(4)) {
            Some(p) => self.view(len, p),
            None => std::ptr::null(),
        }
    }

    pub unsafe fn copy(&mut self, source: *const ArrView) -> *const ArrView {
        let (len, data) = ((*source).len as usize, (*source).data);
        match self.block(len, len.max(4)) {
            Some(p) => {
                std::ptr::copy_nonoverlapping(data, p, len);
                self.view(len, p)
            }
            None => std::ptr::null(),
        }
    }

    pub unsafe fn push(&mut self, source: *const ArrView, bits: u64) -> *const ArrView {
        let (len, data) = ((*source).len as usize, (*source).data);
        if let Some(&i) = self.by_data.get(&(data as usize)) {
            let b = &mut self.blocks[i];
            if b.used == len && len < b.cap {
                b.ptr.add(len).write(bits);
                b.used += 1;
                let p = b.ptr;
                return self.view(len + 1, p);
            }
        }
        match self.block(len + 1, (2 * (len + 1)).max(8)) {
            Some(p) => {
                std::ptr::copy_nonoverlapping(data, p, len);
                p.add(len).write(bits);
                self.view(len + 1, p)
            }
            None => std::ptr::null(),
        }
    }
}
