use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("code buffer length {0} is not a multiple of 4 bytes")]
    UnalignedCode(usize),
    #[error("unsupported AArch64 instruction 0x{word:08x} at pc=0x{pc:x}")]
    UnsupportedInstruction { pc: u64, word: u32 },
}

/// Decoded AArch64 instruction / intermediate representation operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IrOp {
    Nop,
    MovImm { rd: u8, imm: u64 },
    AddImm { rd: u8, rn: u8, imm: u64 },
    AddReg { rd: u8, rn: u8, rm: u8 },
    SubImm { rd: u8, rn: u8, imm: u64 },
    SubReg { rd: u8, rn: u8, rm: u8 },
    MulReg { rd: u8, rn: u8, rm: u8 },
    LdrUoff { rt: u8, rn: u8, byte_offset: u64 },
    StrUoff { rt: u8, rn: u8, byte_offset: u64 },
    Branch { target_va: u64, link: bool },
    Svc { imm16: u16 },
    Ret { rn: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrInstruction {
    pub guest_va: u64,
    pub raw_word: u32,
    pub op: IrOp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrBlock {
    pub entry_va: u64,
    pub instructions: Vec<IrInstruction>,
}

fn sign_extend_26(val: u32) -> i64 {
    let shifted = ((val & 0x03FF_FFFF) << 6) as i32;
    (shifted >> 6) as i64
}

/// Decode a contiguous AArch64 code buffer (32-bit LE words) into a basic-block IR.
pub fn decode_arm64_block(entry_va: u64, code: &[u8]) -> Result<IrBlock, DecodeError> {
    if code.len() % 4 != 0 {
        return Err(DecodeError::UnalignedCode(code.len()));
    }

    let mut instructions = Vec::with_capacity(code.len() / 4);
    for (idx, chunk) in code.chunks_exact(4).enumerate() {
        let pc = entry_va + (idx as u64) * 4;
        let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let op = decode_word(pc, word)?;
        let is_term = matches!(op, IrOp::Ret { .. } | IrOp::Branch { link: false, .. });
        instructions.push(IrInstruction {
            guest_va: pc,
            raw_word: word,
            op,
        });
        if is_term {
            break;
        }
    }

    Ok(IrBlock {
        entry_va,
        instructions,
    })
}

fn decode_word(pc: u64, word: u32) -> Result<IrOp, DecodeError> {
    // NOP: 0xD503201F
    if word == 0xD503_201F {
        return Ok(IrOp::Nop);
    }
    // RET Xn: 1101_0110_0101_1111_0000_00nn_nnn0_0000
    if (word & 0xFFFF_FC1F) == 0xD65F_0000 {
        let rn = ((word >> 5) & 0x1F) as u8;
        return Ok(IrOp::Ret { rn });
    }
    // SVC #imm16: 1101_0100_000i_iiii_iiii_iiii_iii0_0001
    if (word & 0xFFE0_001F) == 0xD400_0001 {
        let imm16 = ((word >> 5) & 0xFFFF) as u16;
        return Ok(IrOp::Svc { imm16 });
    }
    // B #imm26 / BL #imm26
    if (word & 0xFC00_0000) == 0x1400_0000 || (word & 0xFC00_0000) == 0x9400_0000 {
        let link = (word & 0x8000_0000) != 0;
        let offset = sign_extend_26(word) * 4;
        let target_va = (pc as i64).wrapping_add(offset) as u64;
        return Ok(IrOp::Branch { target_va, link });
    }
    // MOVZ Xd/Wd, #imm16, LSL #(hw*16)
    if (word & 0x7F80_0000) == 0x5280_0000 {
        let sf = (word >> 31) & 1;
        let hw = ((word >> 21) & 0x3) as u64;
        if sf == 0 && hw >= 2 {
            return Err(DecodeError::UnsupportedInstruction { pc, word });
        }
        let imm16 = ((word >> 5) & 0xFFFF) as u64;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::MovImm {
            rd,
            imm: imm16 << (hw * 16),
        });
    }
    // ADD Xd, Xn, #imm12 (64-bit)
    if (word & 0xFF80_0000) == 0x9100_0000 {
        let sh = (word >> 22) & 1;
        let imm12 = ((word >> 10) & 0xFFF) as u64;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::AddImm {
            rd,
            rn,
            imm: if sh == 1 { imm12 << 12 } else { imm12 },
        });
    }
    // SUB Xd, Xn, #imm12 (64-bit)
    if (word & 0xFF80_0000) == 0xD100_0000 {
        let sh = (word >> 22) & 1;
        let imm12 = ((word >> 10) & 0xFFF) as u64;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::SubImm {
            rd,
            rn,
            imm: if sh == 1 { imm12 << 12 } else { imm12 },
        });
    }
    // ADD Xd, Xn, Xm (shifted register, LSL #0)
    if (word & 0xFFE0_FC00) == 0x8B00_0000 {
        let rm = ((word >> 16) & 0x1F) as u8;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::AddReg { rd, rn, rm });
    }
    // SUB Xd, Xn, Xm (shifted register, LSL #0)
    if (word & 0xFFE0_FC00) == 0xCB00_0000 {
        let rm = ((word >> 16) & 0x1F) as u8;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::SubReg { rd, rn, rm });
    }
    // MUL Xd, Xn, Xm (MADD Xd, Xn, Xm, XZR)
    if (word & 0xFFE0_FC00) == 0x9B00_7C00 {
        let rm = ((word >> 16) & 0x1F) as u8;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rd = (word & 0x1F) as u8;
        return Ok(IrOp::MulReg { rd, rn, rm });
    }
    // LDR Xt, [Xn, #imm12*8]
    if (word & 0xFFC0_0000) == 0xF940_0000 {
        let imm12 = ((word >> 10) & 0xFFF) as u64;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rt = (word & 0x1F) as u8;
        return Ok(IrOp::LdrUoff {
            rt,
            rn,
            byte_offset: imm12 * 8,
        });
    }
    // STR Xt, [Xn, #imm12*8]
    if (word & 0xFFC0_0000) == 0xF900_0000 {
        let imm12 = ((word >> 10) & 0xFFF) as u64;
        let rn = ((word >> 5) & 0x1F) as u8;
        let rt = (word & 0x1F) as u8;
        return Ok(IrOp::StrUoff {
            rt,
            rn,
            byte_offset: imm12 * 8,
        });
    }

    Err(DecodeError::UnsupportedInstruction { pc, word })
}

/// Deterministic simulated CPU state for executing translated IR blocks without `/dev/kvm`.
#[derive(Debug, Clone)]
pub struct SimulatedCpuState {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    pub memory: Vec<u8>,
    pub syscalls: Vec<u16>,
}

impl SimulatedCpuState {
    pub fn new(mem_size: usize) -> Self {
        Self {
            x: [0u64; 31],
            sp: mem_size as u64,
            pc: 0,
            memory: vec![0u8; mem_size],
            syscalls: Vec::new(),
        }
    }

    fn read_reg(&self, r: u8) -> u64 {
        if r == 31 {
            0
        } else {
            self.x[r as usize]
        }
    }

    fn write_reg(&mut self, r: u8, val: u64) {
        if r < 31 {
            self.x[r as usize] = val;
        }
    }

    fn base_addr(&self, rn: u8) -> u64 {
        if rn == 31 {
            self.sp
        } else {
            self.x[rn as usize]
        }
    }

    pub fn execute_block(&mut self, block: &IrBlock) {
        self.pc = block.entry_va;
        for insn in &block.instructions {
            self.pc = insn.guest_va;
            match insn.op {
                IrOp::Nop => {}
                IrOp::MovImm { rd, imm } => self.write_reg(rd, imm),
                IrOp::AddImm { rd, rn, imm } => {
                    let v = self.read_reg(rn).wrapping_add(imm);
                    self.write_reg(rd, v);
                }
                IrOp::AddReg { rd, rn, rm } => {
                    let v = self.read_reg(rn).wrapping_add(self.read_reg(rm));
                    self.write_reg(rd, v);
                }
                IrOp::SubImm { rd, rn, imm } => {
                    let v = self.read_reg(rn).wrapping_sub(imm);
                    self.write_reg(rd, v);
                }
                IrOp::SubReg { rd, rn, rm } => {
                    let v = self.read_reg(rn).wrapping_sub(self.read_reg(rm));
                    self.write_reg(rd, v);
                }
                IrOp::MulReg { rd, rn, rm } => {
                    let v = self.read_reg(rn).wrapping_mul(self.read_reg(rm));
                    self.write_reg(rd, v);
                }
                IrOp::LdrUoff {
                    rt,
                    rn,
                    byte_offset,
                } => {
                    if let Some((start, end)) = self
                        .base_addr(rn)
                        .checked_add(byte_offset)
                        .and_then(|a| usize::try_from(a).ok())
                        .and_then(|a| a.checked_add(8).map(|e| (a, e)))
                    {
                        if let Some(slice) = self.memory.get(start..end) {
                            let val = u64::from_le_bytes(slice.try_into().unwrap());
                            self.write_reg(rt, val);
                        }
                    }
                }
                IrOp::StrUoff {
                    rt,
                    rn,
                    byte_offset,
                } => {
                    if let Some((start, end)) = self
                        .base_addr(rn)
                        .checked_add(byte_offset)
                        .and_then(|a| usize::try_from(a).ok())
                        .and_then(|a| a.checked_add(8).map(|e| (a, e)))
                    {
                        let val = self.read_reg(rt).to_le_bytes();
                        if let Some(slice) = self.memory.get_mut(start..end) {
                            slice.copy_from_slice(&val);
                        }
                    }
                }
                IrOp::Branch { target_va, link } => {
                    if link {
                        self.write_reg(30, insn.guest_va + 4);
                    }
                    self.pc = target_va;
                }
                IrOp::Svc { imm16 } => self.syscalls.push(imm16),
                IrOp::Ret { rn } => {
                    self.pc = self.read_reg(rn);
                    break;
                }
            }
        }
    }
}
