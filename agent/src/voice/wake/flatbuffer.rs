use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub fn error<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error(message.into()))
}

fn bytes<const N: usize>(data: &[u8], position: usize) -> Result<[u8; N], Error> {
    match position.checked_add(N).and_then(|end| data.get(position..end)) {
        Some(slice) => Ok(slice.try_into().unwrap_or([0; N])),
        None => error(format!("read past the end of the model at {position}")),
    }
}

fn read_u16(data: &[u8], position: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(bytes(data, position)?))
}

fn read_u32(data: &[u8], position: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(bytes(data, position)?))
}

fn follow(data: &[u8], position: usize) -> Result<usize, Error> {
    let offset = read_u32(data, position)? as usize;
    match position.checked_add(offset) {
        Some(target) if target < data.len() => Ok(target),
        _ => error(format!("offset out of range at {position}")),
    }
}

#[derive(Clone, Copy)]
pub struct Table<'a> {
    data: &'a [u8],
    position: usize,
    vtable: usize,
    vtable_size: usize,
}

impl<'a> Table<'a> {
    pub fn root(data: &'a [u8]) -> Result<Self, Error> {
        Table::at(data, follow(data, 0)?)
    }

    fn at(data: &'a [u8], position: usize) -> Result<Self, Error> {
        let relative = i32::from_le_bytes(bytes(data, position)?);
        let vtable = (position as i64) - i64::from(relative);
        if vtable < 0 || vtable as usize >= data.len() {
            return error(format!("vtable out of range at {position}"));
        }
        let vtable = vtable as usize;
        let vtable_size = usize::from(read_u16(data, vtable)?);
        if vtable_size < 4 || vtable + vtable_size > data.len() {
            return error(format!("bad vtable at {vtable}"));
        }
        Ok(Table { data, position, vtable, vtable_size })
    }

    fn field(&self, id: usize) -> Result<Option<usize>, Error> {
        let entry = 4 + 2 * id;
        if entry + 2 > self.vtable_size {
            return Ok(None);
        }
        match read_u16(self.data, self.vtable + entry)? {
            0 => Ok(None),
            offset => Ok(Some(self.position + usize::from(offset))),
        }
    }

    pub fn u8_or(&self, id: usize, default: u8) -> Result<u8, Error> {
        match self.field(id)? {
            Some(position) => Ok(bytes::<1>(self.data, position)?[0]),
            None => Ok(default),
        }
    }

    pub fn i8_or(&self, id: usize, default: i8) -> Result<i8, Error> {
        Ok(self.u8_or(id, default as u8)? as i8)
    }

    pub fn bool_or(&self, id: usize, default: bool) -> Result<bool, Error> {
        Ok(self.u8_or(id, u8::from(default))? != 0)
    }

    pub fn i32_or(&self, id: usize, default: i32) -> Result<i32, Error> {
        match self.field(id)? {
            Some(position) => Ok(i32::from_le_bytes(bytes(self.data, position)?)),
            None => Ok(default),
        }
    }

    pub fn u32_or(&self, id: usize, default: u32) -> Result<u32, Error> {
        Ok(self.i32_or(id, default as i32)? as u32)
    }

    pub fn u64_or(&self, id: usize, default: u64) -> Result<u64, Error> {
        match self.field(id)? {
            Some(position) => Ok(u64::from_le_bytes(bytes(self.data, position)?)),
            None => Ok(default),
        }
    }

    pub fn table(&self, id: usize) -> Result<Option<Table<'a>>, Error> {
        match self.field(id)? {
            Some(position) => Ok(Some(Table::at(self.data, follow(self.data, position)?)?)),
            None => Ok(None),
        }
    }

    pub fn vector(&self, id: usize) -> Result<Option<Vector<'a>>, Error> {
        match self.field(id)? {
            Some(position) => Ok(Some(Vector::at(self.data, follow(self.data, position)?)?)),
            None => Ok(None),
        }
    }

    pub fn bytes(&self, id: usize) -> Result<&'a [u8], Error> {
        match self.vector(id)? {
            Some(vector) => vector.raw(1),
            None => Ok(&[]),
        }
    }

    pub fn string(&self, id: usize) -> Result<String, Error> {
        Ok(String::from_utf8_lossy(self.bytes(id)?).into_owned())
    }

    pub fn tables(&self, id: usize) -> Result<Vec<Table<'a>>, Error> {
        match self.vector(id)? {
            Some(vector) => (0..vector.len).map(|index| vector.table(index)).collect(),
            None => Ok(Vec::new()),
        }
    }

    pub fn i32s(&self, id: usize) -> Result<Vec<i32>, Error> {
        match self.vector(id)? {
            Some(vector) => Ok(vector.raw(4)?.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()),
            None => Ok(Vec::new()),
        }
    }

    pub fn f32s(&self, id: usize) -> Result<Vec<f32>, Error> {
        Ok(self.i32s(id)?.into_iter().map(|bits| f32::from_bits(bits as u32)).collect())
    }

    pub fn i64s(&self, id: usize) -> Result<Vec<i64>, Error> {
        match self.vector(id)? {
            Some(vector) => Ok(vector
                .raw(8)?
                .as_chunks::<8>().0.iter()
                .map(|c| i64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                .collect()),
            None => Ok(Vec::new()),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Vector<'a> {
    data: &'a [u8],
    start: usize,
    pub len: usize,
}

impl<'a> Vector<'a> {
    fn at(data: &'a [u8], position: usize) -> Result<Self, Error> {
        let len = read_u32(data, position)? as usize;
        Ok(Vector { data, start: position + 4, len })
    }

    fn raw(&self, width: usize) -> Result<&'a [u8], Error> {
        match self.len.checked_mul(width).and_then(|size| self.start.checked_add(size)).and_then(|end| self.data.get(self.start..end)) {
            Some(slice) => Ok(slice),
            None => error(format!("vector out of range at {}", self.start)),
        }
    }

    fn table(&self, index: usize) -> Result<Table<'a>, Error> {
        if index >= self.len {
            return error("vector index out of range");
        }
        Table::at(self.data, follow(self.data, self.start + 4 * index)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut data = vec![0u8; 64];
        data[0..4].copy_from_slice(&16u32.to_le_bytes());
        data[4..6].copy_from_slice(&10u16.to_le_bytes());
        data[6..8].copy_from_slice(&12u16.to_le_bytes());
        data[8..10].copy_from_slice(&4u16.to_le_bytes());
        data[10..12].copy_from_slice(&8u16.to_le_bytes());
        data[12..14].copy_from_slice(&0u16.to_le_bytes());
        data[16..20].copy_from_slice(&12i32.to_le_bytes());
        data[20..24].copy_from_slice(&(-7i32).to_le_bytes());
        data[24..28].copy_from_slice(&8u32.to_le_bytes());
        data[32..36].copy_from_slice(&2u32.to_le_bytes());
        data[36..40].copy_from_slice(&5i32.to_le_bytes());
        data[40..44].copy_from_slice(&6i32.to_le_bytes());
        data
    }

    #[test]
    fn reads_scalars_vectors_and_defaults() {
        let data = sample();
        let root = Table::root(&data).unwrap();
        assert_eq!(root.i32_or(0, 0).unwrap(), -7);
        assert_eq!(root.i32s(1).unwrap(), vec![5, 6]);
        assert_eq!(root.i32_or(2, 42).unwrap(), 42);
        assert_eq!(root.i32_or(9, 3).unwrap(), 3);
    }

    #[test]
    fn rejects_out_of_range_offsets() {
        let mut data = sample();
        data[24..28].copy_from_slice(&1000u32.to_le_bytes());
        let root = Table::root(&data).unwrap();
        assert!(root.i32s(1).is_err());
        assert!(Table::root(&data[..2]).is_err());
    }
}
