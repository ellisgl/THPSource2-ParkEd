//! Read-only view of a PE image addressed by virtual address.

use crate::DataError;

#[derive(Debug, Clone, Copy)]
struct Section {
    /// Virtual start (image base + VirtualAddress).
    start: u32,
    /// Max of VirtualSize and SizeOfRawData.
    size: u32,
    /// File offset of the raw section data.
    raw: u32,
    /// Size of the raw section data on disk.
    rsize: u32,
}

/// Loaded PE image. Reads are by virtual address, like the Python `_PEReader`.
#[derive(Debug, Clone)]
pub struct PeImage {
    data: Vec<u8>,
    sections: Vec<Section>,
}

fn u16_at(data: &[u8], off: usize) -> Result<u16, DataError> {
    data.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or(DataError::NotPe)
}

fn u32_at(data: &[u8], off: usize) -> Result<u32, DataError> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(DataError::NotPe)
}

impl PeImage {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self, DataError> {
        if data.len() < 2 || &data[..2] != b"MZ" {
            return Err(DataError::NotPe);
        }
        let pe = u32_at(&data, 0x3c)? as usize;
        if data.get(pe..pe + 4) != Some(b"PE\0\0") {
            return Err(DataError::NotPe);
        }
        let num_sections = u16_at(&data, pe + 6)? as usize;
        let opt_size = u16_at(&data, pe + 20)? as usize;
        // PE32 ImageBase lives at optional_header + 28.
        let image_base = u32_at(&data, pe + 24 + 28)?;
        let mut sections = Vec::with_capacity(num_sections);
        for i in 0..num_sections {
            let o = pe + 24 + opt_size + 40 * i;
            let vsize = u32_at(&data, o + 8)?;
            let va = u32_at(&data, o + 12)?;
            let rsize = u32_at(&data, o + 16)?;
            let raw = u32_at(&data, o + 20)?;
            sections.push(Section {
                start: image_base.wrapping_add(va),
                size: vsize.max(rsize),
                raw,
                rsize,
            });
        }
        Ok(Self { data, sections })
    }

    pub fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        let data = std::fs::read(path)?;
        Self::from_bytes(data)
    }

    /// Reads `length` bytes at the given virtual address.
    pub fn read(&self, va: u32, length: u32) -> Result<&[u8], DataError> {
        for s in &self.sections {
            // va + length must fit entirely in this section's virtual range.
            let end = va
                .checked_add(length)
                .ok_or(DataError::AddressNotMapped(va))?;
            let s_end = s.start.saturating_add(s.size);
            if s.start <= va && end <= s_end {
                let offset = va - s.start;
                if offset + length > s.rsize {
                    return Err(DataError::AddressNotInFile(va));
                }
                let base = s.raw as usize + offset as usize;
                return Ok(&self.data[base..base + length as usize]);
            }
        }
        Err(DataError::AddressNotMapped(va))
    }

    pub fn read_u8(&self, va: u32) -> Result<u8, DataError> {
        Ok(self.read(va, 1)?[0])
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! A minimal synthetic PE32 image with one section at a chosen virtual
    //! address, for unit tests that need the PE reader without a real EXE.

    pub struct PeBuilder {
        pub image_base: u32,
        pub section_va: u32,
        pub section: Vec<u8>,
    }

    impl PeBuilder {
        pub fn build(&self) -> Vec<u8> {
            // Layout:
            //   0x00: "MZ" + padding; 0x3c = e_lfanew.
            //   e_lfanew: "PE\0\0" + COFF(20) + OPT(28+4) + SECT_HDR(40) + RAW
            // We use a tiny optional header: the only field we need is ImageBase
            // at offset 28 within the optional header.
            let pe_off: u32 = 0x80;
            let opt_size: u16 = 32; // 28 bytes up to ImageBase + 4 bytes of ImageBase
            let coff_size: u32 = 24; // "PE\0\0" + COFF(20)
            let sect_hdr_off = pe_off + coff_size + opt_size as u32;
            let raw_off = sect_hdr_off + 40;
            let total = raw_off as usize + self.section.len();

            let mut data = vec![0u8; total.max(0x100)];
            data[..2].copy_from_slice(b"MZ");
            data[0x3c..0x40].copy_from_slice(&pe_off.to_le_bytes());

            data[pe_off as usize..pe_off as usize + 4].copy_from_slice(b"PE\0\0");
            // COFF header fields we care about:
            //   +2: NumberOfSections (u16)
            //   +16: SizeOfOptionalHeader (u16)
            let coff = pe_off as usize + 4;
            data[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
            data[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());

            // Optional header. Only ImageBase at +28 matters.
            let opt = pe_off as usize + 24;
            data[opt + 28..opt + 32].copy_from_slice(&self.image_base.to_le_bytes());

            // Section header. We write only the fields at +8..+24.
            let sh = sect_hdr_off as usize;
            let vsize = self.section.len() as u32;
            let rsize = self.section.len() as u32;
            let va = self.section_va - self.image_base;
            data[sh + 8..sh + 12].copy_from_slice(&vsize.to_le_bytes());
            data[sh + 12..sh + 16].copy_from_slice(&va.to_le_bytes());
            data[sh + 16..sh + 20].copy_from_slice(&rsize.to_le_bytes());
            data[sh + 20..sh + 24].copy_from_slice(&raw_off.to_le_bytes());

            // Raw section bytes.
            data.resize(raw_off as usize + self.section.len(), 0);
            data[raw_off as usize..].copy_from_slice(&self.section);
            data
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::PeBuilder;
    use super::*;

    #[test]
    fn rejects_non_pe() {
        let err = PeImage::from_bytes(vec![0u8; 0x80]).unwrap_err();
        assert!(matches!(err, DataError::NotPe));
    }

    #[test]
    fn reads_bytes_at_virtual_address() {
        let bytes: Vec<u8> = (0..32u8).collect();
        let pe = PeImage::from_bytes(
            PeBuilder {
                image_base: 0x00400000,
                section_va: 0x00500000,
                section: bytes.clone(),
            }
            .build(),
        )
        .unwrap();
        assert_eq!(pe.read(0x00500000, 4).unwrap(), &bytes[..4]);
        assert_eq!(pe.read(0x00500010, 4).unwrap(), &bytes[16..20]);
    }

    #[test]
    fn rejects_unmapped_address() {
        let pe = PeImage::from_bytes(
            PeBuilder {
                image_base: 0x00400000,
                section_va: 0x00500000,
                section: vec![0u8; 32],
            }
            .build(),
        )
        .unwrap();
        let err = pe.read(0x00600000, 4).unwrap_err();
        assert!(matches!(err, DataError::AddressNotMapped(_)));
    }
}
