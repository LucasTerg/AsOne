//! Węzły grafu z pliku ONNX (protobuf `ModelProto`) bez wczytywania wag: wagi (`initializer`)
//! są przeskakiwane, więc nawet model ~1 GB czyta się w ułamku sekundy.
//!
//! Potrzebne wtyczce WebGPU na Linuksie ([`crate::webgpu_ep`]): Dawn pozwala na 16 buforów danych
//! w jednym shaderze (niezależnie od karty – sterowniki Vulkan zgłaszają miliony), a `Split`
//! z 16 i więcej wyjściami potrzebuje o jeden więcej. Takie węzły liczy procesor, reszta zostaje na GPU
//! (RMBG-2.0: 50 z 66 węzłów `Split`).

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

/// Limit buforów danych (storage buffers) w jednym shaderze WebGPU w Dawn.
pub const WEBGPU_MAX_STORAGE_BUFFERS: usize = 16;

/// Największy pojedynczy węzeł, który wczytujemy do pamięci (ochrona przed uszkodzonym plikiem).
const MAX_NODE_BYTES: u64 = 64 << 20;

const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const LEN: u8 = 2;
const FIXED32: u8 = 5;

/// Węzeł głównego grafu: nazwa, rodzaj operacji, liczba (niepustych) wejść i wyjść.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub op_type: String,
    pub inputs: usize,
    pub outputs: usize,
}

/// Węzły głównego grafu modelu (bez podgrafów `If` / `Loop`).
pub fn read_nodes(path: &Path) -> io::Result<Vec<Node>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut r = Stream { inner: BufReader::new(file), pos: 0 };
    let mut nodes = Vec::new();
    while r.pos < len {
        let (field, wire) = r.key()?;
        // ModelProto.graph = 7
        if field == 7 && wire == LEN {
            let end = r.end_of(len)?;
            while r.pos < end {
                let (field, wire) = r.key()?;
                // GraphProto.node = 1
                if field == 1 && wire == LEN {
                    let n = r.varint()?;
                    if n > MAX_NODE_BYTES || r.pos + n > end {
                        return Err(bad("za duży węzeł"));
                    }
                    let mut buf = vec![0; n as usize];
                    r.read_exact(&mut buf)?;
                    nodes.push(parse_node(&buf)?);
                } else {
                    r.skip(wire, end)?;
                }
            }
            if r.pos != end {
                return Err(bad("graf przekracza swoją długość"));
            }
        } else {
            r.skip(wire, len)?;
        }
    }
    Ok(nodes)
}

/// Nazwy węzłów, których shader WebGPU przekroczyłby limit buforów Dawn – do opcji
/// `forceCpuNodeNames` wtyczki (liczone na CPU, reszta grafu zostaje na GPU).
pub fn webgpu_cpu_nodes(path: &Path) -> io::Result<Vec<String>> {
    Ok(read_nodes(path)?
        .into_iter()
        // Split: wejście danych + każde wyjście to osobny bufor (rozmiary części czyta CPU).
        .filter(|n| n.op_type == "Split" && n.outputs + 1 > WEBGPU_MAX_STORAGE_BUFFERS && !n.name.is_empty())
        .map(|n| n.name)
        .collect())
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("ONNX: {msg}"))
}

/// Czytanie strumienia z licznikiem pozycji i przeskakiwaniem pól bez czytania ich treści.
struct Stream {
    inner: BufReader<File>,
    pos: u64,
}

impl Stream {
    fn byte(&mut self) -> io::Result<u8> {
        let mut b = [0u8];
        self.inner.read_exact(&mut b)?;
        self.pos += 1;
        Ok(b[0])
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_exact(buf)?;
        self.pos += buf.len() as u64;
        Ok(())
    }

    fn varint(&mut self) -> io::Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Ok(v);
            }
        }
        Err(bad("za długi varint"))
    }

    fn key(&mut self) -> io::Result<(u64, u8)> {
        let key = self.varint()?;
        Ok((key >> 3, (key & 7) as u8))
    }

    /// Koniec pola o długości z nagłówka (nie dalej niż `limit`).
    fn end_of(&mut self, limit: u64) -> io::Result<u64> {
        let n = self.varint()?;
        self.pos.checked_add(n).filter(|&end| end <= limit).ok_or_else(|| bad("pole poza plikiem"))
    }

    fn skip(&mut self, wire: u8, limit: u64) -> io::Result<()> {
        let n = match wire {
            VARINT => return self.varint().map(drop),
            FIXED64 => 8,
            FIXED32 => 4,
            LEN => self.varint()?,
            _ => return Err(bad("nieznany typ pola")),
        };
        if self.pos.checked_add(n).is_none_or(|end| end > limit) {
            return Err(bad("pole poza plikiem"));
        }
        let off = i64::try_from(n).map_err(|_| bad("pole poza plikiem"))?;
        self.inner.seek_relative(off)?;
        self.pos += n;
        Ok(())
    }
}

/// `NodeProto`: input = 1, output = 2, name = 3, op_type = 4 (reszta pomijana).
fn parse_node(b: &[u8]) -> io::Result<Node> {
    fn varint(b: &[u8], i: &mut usize) -> io::Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *b.get(*i).ok_or_else(|| bad("ucięty węzeł"))?;
            *i += 1;
            v |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(v);
            }
        }
        Err(bad("za długi varint"))
    }
    let mut node = Node::default();
    let mut i = 0;
    while i < b.len() {
        let key = varint(b, &mut i)?;
        let n = match (key & 7) as u8 {
            VARINT => {
                varint(b, &mut i)?;
                continue;
            }
            FIXED64 => 8,
            FIXED32 => 4,
            LEN => varint(b, &mut i)?,
            _ => return Err(bad("nieznany typ pola")),
        };
        let end = usize::try_from(n).ok().and_then(|n| i.checked_add(n)).filter(|&e| e <= b.len());
        let end = end.ok_or_else(|| bad("ucięty węzeł"))?;
        let value = &b[i..end];
        i = end;
        if (key & 7) as u8 != LEN {
            continue;
        }
        match key >> 3 {
            1 if !value.is_empty() => node.inputs += 1,
            2 if !value.is_empty() => node.outputs += 1,
            3 => node.name = String::from_utf8_lossy(value).into_owned(),
            4 => node.op_type = String::from_utf8_lossy(value).into_owned(),
            _ => {}
        }
    }
    Ok(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn field(num: u64, payload: &[u8], out: &mut Vec<u8>) {
        varint((num << 3) | u64::from(LEN), out);
        varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn node(name: &str, op: &str, inputs: usize, outputs: usize) -> Vec<u8> {
        let mut n = Vec::new();
        for k in 0..inputs {
            field(1, format!("{name}_in{k}").as_bytes(), &mut n);
        }
        // Puste wejście = pominięte opcjonalne – nie liczy się.
        field(1, b"", &mut n);
        for k in 0..outputs {
            field(2, format!("{name}_out{k}").as_bytes(), &mut n);
        }
        field(3, name.as_bytes(), &mut n);
        field(4, op.as_bytes(), &mut n);
        // Atrybut (axis) – pomijany.
        field(5, &[8, 1], &mut n);
        n
    }

    fn model() -> Vec<u8> {
        let mut graph = Vec::new();
        field(1, &node("duzy", "Split", 2, 16), &mut graph);
        field(1, &node("maly", "Split", 2, 15), &mut graph);
        // Wagi (initializer = 5) – przeskakiwane bez czytania.
        field(5, &vec![0xAB; 300_000], &mut graph);
        field(1, &node("laczenie", "Concat", 20, 1), &mut graph);
        field(1, &node("", "Split", 1, 32), &mut graph);
        field(1, &node("bardzo_duzy", "Split", 1, 32), &mut graph);
        let mut m = Vec::new();
        varint(8, &mut m); // ir_version = 1 (varint)
        varint(10, &mut m);
        field(7, &graph, &mut m);
        field(8, &[10, 0, 16, 17], &mut m); // opset_import
        m
    }

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("asone-onnx-{}-{name}.onnx", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn wezly_bez_wczytywania_wag() {
        let p = temp_file("wezly", &model());
        let nodes = read_nodes(&p).unwrap();
        assert_eq!(nodes.len(), 5);
        assert_eq!(nodes[0], Node { name: "duzy".into(), op_type: "Split".into(), inputs: 2, outputs: 16 });
        assert_eq!(nodes[2].op_type, "Concat");
        assert_eq!(nodes[2].inputs, 20);
        // Split z ≥ 16 wyjściami (17 buforów) – na CPU; 15 wyjść mieści się w limicie, Concat GPU dzieli sam.
        assert_eq!(webgpu_cpu_nodes(&p).unwrap(), ["duzy", "bardzo_duzy"]);
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn uszkodzony_plik_to_blad_a_nie_panika() {
        let m = model();
        for cut in [3, m.len() / 2, m.len() - 3] {
            let p = temp_file(&format!("uciety-{cut}"), &m[..cut]);
            assert!(read_nodes(&p).is_err(), "ucięty w {cut}");
            std::fs::remove_file(p).unwrap();
        }
        let p = temp_file("smieci", &[0xFF; 64]);
        assert!(read_nodes(&p).is_err());
        std::fs::remove_file(p).unwrap();
        assert!(read_nodes(Path::new("/nie/istnieje.onnx")).is_err());
    }
}
