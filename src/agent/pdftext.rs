//! The text of a PDF, read by Ghost itself: no other program, nothing to install.
//!
//! Every object in the file is found by looking at the bytes, so a damaged cross-reference
//! table does not matter. Text is placed by its position on the page: words on one line stay on
//! one line, columns of a table are kept apart with " | ".

use anyhow::{bail, Result};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::time::{Duration, Instant};

const MAX_STREAM: u64 = 64 * 1024 * 1024;
const MAX_PAGES: usize = 3_000;
const MAX_SCANS: usize = 20;
const TIME: Duration = Duration::from_secs(25);

type Dict = HashMap<String, Obj>;

#[derive(Debug, Clone, PartialEq)]
enum Obj {
    Null,
    Bool(bool),
    Num(f64),
    Name(String),
    Str(Vec<u8>),
    Arr(Vec<Obj>),
    Dict(Dict),
    Ref(u32),
    Stream(Dict, usize, usize),
    Op(String),
}

impl Obj {
    fn num(&self) -> Option<f64> {
        if let Obj::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    fn name(&self) -> Option<&str> {
        if let Obj::Name(n) = self {
            Some(n)
        } else {
            None
        }
    }
    fn dict(&self) -> Option<&Dict> {
        match self {
            Obj::Dict(d) | Obj::Stream(d, ..) => Some(d),
            _ => None,
        }
    }
}

// ── Reading objects ──────────────────────────────────────────────────────────

struct Lex<'a> {
    b: &'a [u8],
    i: usize,
}

fn white(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn delimiter(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

impl<'a> Lex<'a> {
    fn at(&self, off: usize) -> u8 {
        self.b.get(self.i + off).copied().unwrap_or(0)
    }

    fn skip(&mut self) {
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if white(c) {
                self.i += 1;
            } else if c == b'%' {
                while self.i < self.b.len() && !matches!(self.b[self.i], 10 | 13) {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }

    fn obj(&mut self, depth: usize) -> Option<Obj> {
        self.skip();
        if self.i >= self.b.len() || depth > 60 {
            return None;
        }
        match self.b[self.i] {
            b'<' if self.at(1) == b'<' => {
                self.i += 2;
                let mut d = Dict::new();
                loop {
                    self.skip();
                    if self.i >= self.b.len() {
                        break;
                    }
                    if self.b[self.i] == b'>' {
                        self.i += if self.at(1) == b'>' { 2 } else { 1 };
                        break;
                    }
                    let before = self.i;
                    match self.obj(depth + 1) {
                        Some(Obj::Name(k)) => match self.obj(depth + 1) {
                            Some(Obj::Op(_)) | None => break,
                            Some(v) => {
                                d.insert(k, v);
                            }
                        },
                        Some(Obj::Op(o)) if o.len() > 1 => {
                            self.i = before;
                            break;
                        }
                        Some(_) => {}
                        None => break,
                    }
                }
                Some(Obj::Dict(d))
            }
            b'<' => {
                self.i += 1;
                let mut digits = Vec::new();
                while self.i < self.b.len() && self.b[self.i] != b'>' {
                    if let Some(v) = char::from(self.b[self.i]).to_digit(16) {
                        digits.push(v as u8);
                    }
                    self.i += 1;
                }
                self.i += 1;
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                Some(Obj::Str(
                    digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect(),
                ))
            }
            b'(' => Some(Obj::Str(self.literal())),
            b'/' => {
                self.i += 1;
                let mut name = Vec::new();
                while self.i < self.b.len() && !white(self.b[self.i]) && !delimiter(self.b[self.i])
                {
                    let hex = (
                        char::from(self.at(1)).to_digit(16),
                        char::from(self.at(2)).to_digit(16),
                    );
                    match (self.b[self.i], hex) {
                        (b'#', (Some(h), Some(l))) => {
                            name.push((h << 4 | l) as u8);
                            self.i += 3;
                        }
                        (c, _) => {
                            name.push(c);
                            self.i += 1;
                        }
                    }
                }
                Some(Obj::Name(String::from_utf8_lossy(&name).into_owned()))
            }
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    self.skip();
                    if self.i >= self.b.len() {
                        break;
                    }
                    if self.b[self.i] == b']' {
                        self.i += 1;
                        break;
                    }
                    let before = self.i;
                    match self.obj(depth + 1) {
                        Some(Obj::Op(o))
                            if matches!(o.as_str(), "endobj" | "endstream" | "stream") =>
                        {
                            self.i = before;
                            break;
                        }
                        Some(Obj::Op(_)) => {}
                        Some(o) => out.push(o),
                        None => break,
                    }
                }
                Some(Obj::Arr(out))
            }
            c if c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.') => {
                let start = self.i;
                self.i += 1;
                while self.i < self.b.len()
                    && (self.b[self.i].is_ascii_digit() || matches!(self.b[self.i], b'.' | b'-'))
                {
                    self.i += 1;
                }
                let word = std::str::from_utf8(&self.b[start..self.i]).unwrap_or("0");
                let n: f64 = word.parse().unwrap_or_else(|_| {
                    // "12.5-3" and the like appear in real files: what comes before is the number.
                    let cut = word[1..].find('-').map_or(word.len(), |k| k + 1);
                    word[..cut].parse().unwrap_or(0.0)
                });
                // "12 0 R" is a reference.
                if n >= 0.0 && n.fract() == 0.0 && n <= u32::MAX as f64 && !word.contains('.') {
                    let keep = self.i;
                    self.skip();
                    let g = self.i;
                    while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                    if self.i > g && self.i - g <= 5 {
                        self.skip();
                        let end = self.at(1);
                        if self.at(0) == b'R'
                            && (white(end) || delimiter(end) || self.i + 1 >= self.b.len())
                        {
                            self.i += 1;
                            return Some(Obj::Ref(n as u32));
                        }
                    }
                    self.i = keep;
                }
                Some(Obj::Num(n))
            }
            c if delimiter(c) => {
                self.i += 1;
                Some(Obj::Op(char::from(c).to_string()))
            }
            _ => {
                let start = self.i;
                while self.i < self.b.len() && !white(self.b[self.i]) && !delimiter(self.b[self.i])
                {
                    self.i += 1;
                }
                Some(match &self.b[start..self.i] {
                    b"true" => Obj::Bool(true),
                    b"false" => Obj::Bool(false),
                    b"null" => Obj::Null,
                    w => Obj::Op(String::from_utf8_lossy(w).into_owned()),
                })
            }
        }
    }

    fn literal(&mut self) -> Vec<u8> {
        self.i += 1;
        let (mut out, mut depth) = (Vec::new(), 1);
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'(' => {
                    depth += 1;
                    out.push(c);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(c);
                }
                b'\\' => {
                    let e = self.at(0);
                    self.i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.at(0) == b'\n' {
                                self.i += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut v = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.at(0) {
                                    d @ b'0'..=b'7' => {
                                        v = v * 8 + u32::from(d - b'0');
                                        self.i += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        e => out.push(e),
                    }
                }
                c => out.push(c),
            }
        }
        out
    }
}

fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> {
    if from >= b.len() {
        return None;
    }
    b[from..]
        .windows(what.len())
        .position(|w| w == what)
        .map(|p| p + from)
}

// ── Streams ──────────────────────────────────────────────────────────────────

fn inflate(data: &[u8]) -> Vec<u8> {
    // A damaged end still leaves what came before it.
    let mut out = Vec::new();
    let _ = flate2::read::ZlibDecoder::new(data)
        .take(MAX_STREAM)
        .read_to_end(&mut out);
    if out.is_empty() && data.len() > 2 {
        let _ = flate2::read::DeflateDecoder::new(&data[2..])
            .take(MAX_STREAM)
            .read_to_end(&mut out);
    }
    out
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let (mut out, mut group) = (Vec::new(), Vec::new());
    for c in data {
        match c {
            b'~' => break,
            b'z' if group.is_empty() => out.extend([0; 4]),
            b'!'..=b'u' => {
                group.push(u32::from(c - b'!'));
                if group.len() == 5 {
                    let v = group
                        .iter()
                        .fold(0u32, |v, d| v.wrapping_mul(85).wrapping_add(*d));
                    out.extend(v.to_be_bytes());
                    group.clear();
                }
            }
            _ => {}
        }
    }
    if group.len() > 1 {
        let n = group.len() - 1;
        group.resize(5, 84);
        let v = group
            .iter()
            .fold(0u32, |v, d| v.wrapping_mul(85).wrapping_add(*d));
        out.extend(&v.to_be_bytes()[..n]);
    }
    out
}

fn lzw(data: &[u8], early: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut table: Vec<Vec<u8>> = Vec::new();
    let reset = |t: &mut Vec<Vec<u8>>| {
        t.clear();
        t.extend((0..256).map(|c| vec![c as u8]));
        t.push(vec![]);
        t.push(vec![]);
    };
    reset(&mut table);
    let (mut bits, mut have, mut width) = (0u32, 0u32, 9u32);
    let mut prev: Option<Vec<u8>> = None;
    for byte in data {
        bits = bits << 8 | u32::from(*byte);
        have += 8;
        while have >= width {
            let code = (bits >> (have - width) & ((1 << width) - 1)) as usize;
            have -= width;
            if code == 256 {
                reset(&mut table);
                width = 9;
                prev = None;
                continue;
            }
            if code == 257 || out.len() as u64 > MAX_STREAM {
                return out;
            }
            let entry = match (table.get(code), &prev) {
                (Some(e), _) => e.clone(),
                (None, Some(p)) => {
                    let mut e = p.clone();
                    e.push(p[0]);
                    e
                }
                _ => return out,
            };
            out.extend(&entry);
            if let Some(mut p) = prev.take() {
                if let Some(first) = entry.first() {
                    p.push(*first);
                }
                if table.len() < 4096 {
                    table.push(p);
                }
            }
            prev = Some(entry);
            let n = table.len() + usize::from(early);
            width = if n >= 2048 {
                12
            } else if n >= 1024 {
                11
            } else if n >= 512 {
                10
            } else {
                9
            };
        }
    }
    out
}

fn run_length(data: &[u8]) -> Vec<u8> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < data.len() {
        match data[i] {
            128 => break,
            n @ 0..=127 => {
                let end = (i + 2 + n as usize).min(data.len());
                out.extend(&data[(i + 1).min(end)..end]);
                i = end;
            }
            n => {
                if let Some(v) = data.get(i + 1) {
                    out.extend(std::iter::repeat_n(*v, 257 - n as usize));
                }
                i += 2;
            }
        }
    }
    out
}

fn unpredict(data: Vec<u8>, predictor: i64, columns: usize, colors: usize, bits: usize) -> Vec<u8> {
    let row = (columns * colors * bits).div_ceil(8).max(1);
    let px = (colors * bits).div_ceil(8).max(1);
    if predictor == 2 && bits == 8 {
        let mut data = data;
        for line in data.chunks_mut(row) {
            for k in px..line.len() {
                line[k] = line[k].wrapping_add(line[k - px]);
            }
        }
        return data;
    }
    if predictor < 10 {
        return data;
    }
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0u8; row];
    for line in data.chunks(row + 1) {
        let mut cur = line[1..].to_vec();
        cur.resize(row, 0);
        for k in 0..row {
            let a = if k >= px { cur[k - px] } else { 0 };
            let b = above[k];
            let c = if k >= px { above[k - px] } else { 0 };
            let add = match line[0] {
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let p = i32::from(a) + i32::from(b) - i32::from(c);
                    let (pa, pb, pc) = (
                        (p - i32::from(a)).abs(),
                        (p - i32::from(b)).abs(),
                        (p - i32::from(c)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => 0,
            };
            cur[k] = cur[k].wrapping_add(add);
        }
        out.extend(&cur);
        above = cur;
    }
    out
}

// ── The file ─────────────────────────────────────────────────────────────────

struct Pdf<'a> {
    b: &'a [u8],
    objs: HashMap<u32, Obj>,
    root: Option<u32>,
    encrypted: bool,
}

impl<'a> Pdf<'a> {
    fn open(b: &'a [u8]) -> Result<Self> {
        if find(&b[..b.len().min(2048)], b"%PDF-", 0).is_none() {
            bail!("this is not a PDF file, whatever its name says");
        }
        let mut pdf = Pdf {
            b,
            objs: HashMap::new(),
            root: None,
            encrypted: false,
        };
        let mut found: Vec<(u32, Obj)> = Vec::new();
        let mut i = 0;
        while let Some(p) = find(b, b" obj", i) {
            i = p + 4;
            let Some(num) = pdf.number_before(p) else {
                continue;
            };
            let mut lex = Lex { b, i: p + 4 };
            let Some(obj) = lex.obj(0) else { continue };
            if let Obj::Dict(d) = obj {
                lex.skip();
                if b.get(lex.i..).is_some_and(|r| r.starts_with(b"stream")) {
                    let mut start = lex.i + 6;
                    if b.get(start) == Some(&13) {
                        start += 1;
                    }
                    if b.get(start) == Some(&10) {
                        start += 1;
                    }
                    let start = start.min(b.len());
                    let said = d
                        .get("Length")
                        .and_then(Obj::num)
                        .map(|n| start + n.max(0.0) as usize)
                        .filter(|e| {
                            *e <= b.len() && {
                                let rest = &b[*e..b.len().min(*e + 24)];
                                let lead = rest.iter().take_while(|c| white(**c)).count();
                                rest[lead..].starts_with(b"endstream")
                            }
                        });
                    let end = said.unwrap_or_else(|| {
                        let mut e = find(b, b"endstream", start).unwrap_or(b.len());
                        if e > start && b[e - 1] == 10 {
                            e -= 1;
                        }
                        if e > start && b[e - 1] == 13 {
                            e -= 1;
                        }
                        e
                    });
                    i = end;
                    found.push((num, Obj::Stream(d, start, end)));
                } else {
                    i = lex.i;
                    found.push((num, Obj::Dict(d)));
                }
            } else {
                i = lex.i.max(i);
                found.push((num, obj));
            }
        }
        let mut t = 0;
        while let Some(p) = find(b, b"trailer", t) {
            t = p + 7;
            if let Some(Obj::Dict(d)) = (Lex { b, i: t }).obj(0) {
                pdf.trailer(&d);
            }
        }
        for (_, o) in &found {
            if let Obj::Stream(d, ..) = o {
                if d.get("Type").and_then(Obj::name) == Some("XRef") {
                    pdf.trailer(&d.clone());
                }
            }
        }
        if pdf.encrypted {
            bail!("this PDF is locked (encrypted), so its text cannot be read from the file. If the user can open it, open it and look at the pages with see_screen, or ask them for a copy without a password");
        }
        // Lengths of packed streams may be references: the plain objects come first.
        let mut newest: HashMap<u32, usize> = HashMap::new();
        for (place, (n, o)) in found.iter().enumerate() {
            pdf.objs.insert(*n, o.clone());
            newest.insert(*n, place);
        }
        for (place, (_, o)) in found.iter().enumerate() {
            let Obj::Stream(d, s, e) = o else { continue };
            if d.get("Type").and_then(Obj::name) != Some("ObjStm") {
                continue;
            }
            let data = pdf.decode(d, &b[*s..*e]);
            let first = pdf.get(d, "First").and_then(|o| o.num()).unwrap_or(0.0) as usize;
            let count = pdf.get(d, "N").and_then(|o| o.num()).unwrap_or(0.0) as usize;
            let mut head = Lex { b: &data, i: 0 };
            let mut places = Vec::new();
            for _ in 0..count.min(100_000) {
                let (Some(Obj::Num(n)), Some(Obj::Num(off))) = (head.obj(0), head.obj(0)) else {
                    break;
                };
                places.push((n as u32, first + off as usize));
            }
            for (n, off) in places {
                // A later change of the file keeps its own version.
                if off < data.len() && newest.get(&n).is_none_or(|p| *p <= place) {
                    newest.insert(n, place);
                    if let Some(o) = (Lex { b: &data, i: off }).obj(0) {
                        pdf.objs.insert(n, o);
                    }
                }
            }
        }
        if pdf.root.is_none_or(|r| !pdf.objs.contains_key(&r)) {
            pdf.root = pdf
                .objs
                .iter()
                .find(|(_, o)| {
                    o.dict().and_then(|d| d.get("Type")).and_then(Obj::name) == Some("Catalog")
                })
                .map(|(n, _)| *n);
        }
        Ok(pdf)
    }

    fn trailer(&mut self, d: &Dict) {
        if let Some(Obj::Ref(r)) = d.get("Root") {
            self.root = Some(*r);
        }
        if d.get("Encrypt").is_some_and(|e| *e != Obj::Null) {
            self.encrypted = true;
        }
    }

    /// The object number of "12 0" just before a position.
    fn number_before(&self, p: usize) -> Option<u32> {
        let digits = |mut j: usize| {
            let end = j;
            while j > 0 && self.b[j - 1].is_ascii_digit() {
                j -= 1;
            }
            (j, end)
        };
        let (g, ge) = digits(p);
        if g == ge || g == 0 || !white(self.b[g - 1]) {
            return None;
        }
        let mut j = g;
        while j > 0 && white(self.b[j - 1]) {
            j -= 1;
        }
        let (n, ne) = digits(j);
        if n == ne || ne - n > 9 {
            return None;
        }
        std::str::from_utf8(&self.b[n..ne]).ok()?.parse().ok()
    }

    fn resolve(&self, o: &Obj) -> Option<Obj> {
        let mut o = o.clone();
        for _ in 0..12 {
            match o {
                Obj::Ref(r) => o = self.objs.get(&r)?.clone(),
                o => return Some(o),
            }
        }
        None
    }

    fn get(&self, d: &Dict, key: &str) -> Option<Obj> {
        self.resolve(d.get(key)?)
    }

    fn get_dict(&self, d: &Dict, key: &str) -> Option<Dict> {
        self.get(d, key)?.dict().cloned()
    }

    fn list(&self, o: Option<Obj>) -> Vec<Obj> {
        match o {
            Some(Obj::Arr(a)) => a.iter().filter_map(|x| self.resolve(x)).collect(),
            Some(Obj::Null) | None => vec![],
            Some(o) => vec![o],
        }
    }

    fn decode(&self, d: &Dict, raw: &[u8]) -> Vec<u8> {
        let filters = self.list(self.get(d, "Filter").or_else(|| self.get(d, "F")));
        let parms = self.list(self.get(d, "DecodeParms").or_else(|| self.get(d, "DP")));
        let mut data = raw.to_vec();
        for (k, f) in filters.iter().enumerate() {
            let p = parms
                .get(k)
                .and_then(Obj::dict)
                .cloned()
                .unwrap_or_default();
            let int = |key: &str, or: f64| self.get(&p, key).and_then(|o| o.num()).unwrap_or(or);
            let early = int("EarlyChange", 1.0) != 0.0;
            data = match f.name().unwrap_or("") {
                "FlateDecode" | "Fl" => inflate(&data),
                "LZWDecode" | "LZW" => lzw(&data, early),
                "ASCII85Decode" | "A85" => ascii85(&data),
                "ASCIIHexDecode" | "AHx" => {
                    let digits: Vec<u8> = data
                        .iter()
                        .take_while(|c| **c != b'>')
                        .filter_map(|c| char::from(*c).to_digit(16).map(|v| v as u8))
                        .collect();
                    digits
                        .chunks(2)
                        .map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0))
                        .collect()
                }
                "RunLengthDecode" | "RL" => run_length(&data),
                _ => return vec![], // pictures
            };
            let predictor = int("Predictor", 1.0) as i64;
            if predictor > 1 {
                data = unpredict(
                    data,
                    predictor,
                    int("Columns", 1.0).max(1.0) as usize,
                    int("Colors", 1.0).max(1.0) as usize,
                    int("BitsPerComponent", 8.0).max(1.0) as usize,
                );
            }
        }
        data
    }

    fn stream(&self, o: &Obj) -> Vec<u8> {
        match self.resolve(o) {
            Some(Obj::Stream(d, s, e)) => self.decode(&d, &self.b[s..e]),
            Some(Obj::Arr(a)) => {
                let mut out = Vec::new();
                for part in &a {
                    out.extend(self.stream(part));
                    out.push(b'\n');
                }
                out
            }
            _ => vec![],
        }
    }

    /// Every page with the resources it uses, in reading order.
    fn pages(&self) -> Vec<(Dict, Dict)> {
        let mut out = Vec::new();
        if let Some(catalog) = self
            .root
            .and_then(|r| self.objs.get(&r))
            .and_then(Obj::dict)
        {
            if let Some(top) = catalog.get("Pages") {
                self.walk(top, &Dict::new(), &mut HashSet::new(), &mut out, 0);
            }
        }
        if out.is_empty() {
            let mut loose: Vec<(&u32, &Dict)> = self
                .objs
                .iter()
                .filter_map(|(n, o)| Some((n, o.dict()?)))
                .filter(|(_, d)| d.get("Type").and_then(Obj::name) == Some("Page"))
                .collect();
            loose.sort_by_key(|(n, _)| **n);
            out.extend(
                loose
                    .into_iter()
                    .take(MAX_PAGES)
                    .map(|(_, d)| (d.clone(), self.get_dict(d, "Resources").unwrap_or_default())),
            );
        }
        out
    }

    fn walk(
        &self,
        node: &Obj,
        inherited: &Dict,
        seen: &mut HashSet<u32>,
        out: &mut Vec<(Dict, Dict)>,
        depth: usize,
    ) {
        if let Obj::Ref(r) = node {
            if !seen.insert(*r) {
                return;
            }
        }
        if depth > 40 || out.len() >= MAX_PAGES {
            return;
        }
        let Some(o) = self.resolve(node) else { return };
        let Some(d) = o.dict() else { return };
        let res = self
            .get_dict(d, "Resources")
            .unwrap_or_else(|| inherited.clone());
        match self.get(d, "Kids") {
            Some(Obj::Arr(kids)) => {
                for k in &kids {
                    self.walk(k, &res, seen, out, depth + 1);
                }
            }
            _ => out.push((d.clone(), res)),
        }
    }
}

// ── Fonts ────────────────────────────────────────────────────────────────────

struct Font {
    /// How many bytes a code has; empty = always one.
    codes: Vec<(usize, u32, u32)>,
    wide: bool,
    unicode: HashMap<u32, String>,
    simple: Vec<Option<String>>,
    utf16: bool,
    widths: HashMap<u32, f64>,
    default_width: f64,
}

fn utf16be(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks(2)
        .map(|c| u16::from(c[0]) << 8 | u16::from(c.get(1).copied().unwrap_or(0)))
        .collect();
    String::from_utf16_lossy(&units)
}

fn code_of(b: &[u8]) -> u32 {
    b.iter().take(4).fold(0, |v, c| v << 8 | u32::from(*c))
}

/// The characters of Mac encoding from 0x80 on.
const MAC: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
/// Windows Latin from 0x80 to 0x9f.
const WIN: &str = "€•‚ƒ„…†‡ˆ‰Š‹Œ•Ž••‘’“”•–—˜™š›œ•žŸ";

/// Names of the glyphs that are not their own letter.
const GLYPHS: &str = "space: |exclam:!|quotedbl:\"|numbersign:#|dollar:$|percent:%|ampersand:&|quotesingle:'|quoteright:’|quoteleft:‘|parenleft:(|parenright:)|asterisk:*|plus:+|comma:,|hyphen:-|sfthyphen:-|minus:-|period:.|slash:/|zero:0|one:1|two:2|three:3|four:4|five:5|six:6|seven:7|eight:8|nine:9|colon::|semicolon:;|less:<|equal:=|greater:>|question:?|at:@|bracketleft:[|backslash:\\|bracketright:]|asciicircum:^|underscore:_|grave:`|braceleft:{|braceright:}|asciitilde:~|quotedblleft:“|quotedblright:”|quotedblbase:„|quotesinglbase:‚|guillemotleft:«|guillemotright:»|guilsinglleft:‹|guilsinglright:›|endash:–|emdash:—|bullet:•|periodcentered:·|ellipsis:…|dagger:†|daggerdbl:‡|section:§|paragraph:¶|copyright:©|registered:®|trademark:™|degree:°|cent:¢|sterling:£|yen:¥|Euro:€|rupee:₹|currency:¤|multiply:×|divide:÷|plusminus:±|fraction:/|onehalf:½|onequarter:¼|threequarters:¾|fi:fi|fl:fl|ff:ff|ffi:ffi|ffl:ffl|germandbls:ß|ae:æ|AE:Æ|oe:œ|OE:Œ|oslash:ø|Oslash:Ø|aacute:á|agrave:à|acircumflex:â|adieresis:ä|atilde:ã|aring:å|eacute:é|egrave:è|ecircumflex:ê|edieresis:ë|iacute:í|igrave:ì|icircumflex:î|idieresis:ï|oacute:ó|ograve:ò|ocircumflex:ô|odieresis:ö|otilde:õ|uacute:ú|ugrave:ù|ucircumflex:û|udieresis:ü|yacute:ý|ydieresis:ÿ|ntilde:ñ|ccedilla:ç|Aacute:Á|Agrave:À|Acircumflex:Â|Adieresis:Ä|Atilde:Ã|Aring:Å|Eacute:É|Egrave:È|Ecircumflex:Ê|Edieresis:Ë|Iacute:Í|Igrave:Ì|Oacute:Ó|Ograve:Ò|Ocircumflex:Ô|Odieresis:Ö|Otilde:Õ|Uacute:Ú|Ugrave:Ù|Udieresis:Ü|Ntilde:Ñ|Ccedilla:Ç|scaron:š|Scaron:Š|zcaron:ž|Zcaron:Ž|dotlessi:ı|nbspace: |nonbreakingspace: |alpha:α|beta:β|gamma:γ|delta:δ|epsilon:ε|lambda:λ|mu:μ|pi:π|sigma:σ|theta:θ|omega:ω|Delta:Δ|Omega:Ω|Sigma:Σ|infinity:∞|lessequal:≤|greaterequal:≥|notequal:≠|approxequal:≈|arrowright:→|arrowleft:←|arrowup:↑|arrowdown:↓|checkmark:✓|bar:%%";

fn glyph(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    if base.is_empty() {
        return None;
    }
    if base.contains('_') {
        return base.split('_').map(glyph).collect();
    }
    if base == "bar" {
        return Some("|".into());
    }
    if base.chars().count() == 1 {
        return Some(base.into());
    }
    if let Some(hex) = base
        .strip_prefix("uni")
        .filter(|h| h.len() >= 4 && h.len() % 4 == 0 && h.chars().all(|c| c.is_ascii_hexdigit()))
    {
        let units: Vec<u16> = (0..hex.len() / 4)
            .filter_map(|k| u16::from_str_radix(&hex[k * 4..k * 4 + 4], 16).ok())
            .collect();
        return String::from_utf16(&units).ok();
    }
    if let Some(c) = base
        .strip_prefix('u')
        .filter(|h| (4..=6).contains(&h.len()))
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .and_then(char::from_u32)
    {
        return Some(c.to_string());
    }
    GLYPHS
        .split('|')
        .filter_map(|p| p.split_once(':'))
        .find(|(n, _)| *n == base)
        .map(|(_, c)| c.to_string())
}

fn base_table(encoding: &str) -> Vec<Option<String>> {
    let mut t: Vec<Option<String>> = (0..256u32)
        .map(|c| {
            if (32..127).contains(&c) || c >= 160 {
                char::from_u32(c).map(String::from)
            } else {
                None
            }
        })
        .collect();
    let high: Vec<char> = if encoding == "MacRomanEncoding" {
        MAC.chars().collect()
    } else {
        WIN.chars().collect()
    };
    for (k, c) in high.iter().take(128).enumerate() {
        t[128 + k] = Some(c.to_string());
    }
    t[9] = Some(" ".into());
    t[160] = Some(" ".into());
    t
}

impl Font {
    fn load(pdf: &Pdf, d: &Dict) -> Font {
        let type0 = pdf
            .get(d, "Subtype")
            .and_then(|s| s.name().map(str::to_owned))
            .as_deref()
            == Some("Type0");
        let mut f = Font {
            codes: vec![],
            wide: type0,
            unicode: HashMap::new(),
            simple: vec![],
            utf16: false,
            widths: HashMap::new(),
            default_width: if type0 { 1000.0 } else { 500.0 },
        };
        if let Some(o) = d.get("ToUnicode") {
            f.cmap(&pdf.stream(o));
        }
        let encoding = pdf.get(d, "Encoding");
        if type0 {
            let name = encoding
                .as_ref()
                .and_then(Obj::name)
                .unwrap_or("")
                .to_owned();
            f.utf16 = name.contains("UCS2") || name.contains("UTF16");
            let child = pdf.list(pdf.get(d, "DescendantFonts")).into_iter().next();
            if let Some(c) = child.as_ref().and_then(Obj::dict) {
                f.default_width = pdf.get(c, "DW").and_then(|o| o.num()).unwrap_or(1000.0);
                let w = pdf.list(pdf.get(c, "W"));
                let mut k = 0;
                while k + 1 < w.len() {
                    let from = w[k].num().unwrap_or(0.0).max(0.0) as u32;
                    match &w[k + 1] {
                        Obj::Arr(list) => {
                            for (n, v) in list.iter().enumerate() {
                                if let Some(v) = pdf.resolve(v).and_then(|v| v.num()) {
                                    f.widths.insert(from + n as u32, v);
                                }
                            }
                            k += 2;
                        }
                        Obj::Num(to) if k + 2 < w.len() => {
                            let v = w[k + 2].num().unwrap_or(1000.0);
                            for c in from..=(*to as u32).min(from.saturating_add(70_000)) {
                                f.widths.insert(c, v);
                            }
                            k += 3;
                        }
                        _ => break,
                    }
                }
            }
            return f;
        }
        let scale = match pdf.get(d, "FontMatrix") {
            Some(Obj::Arr(m)) => m.first().and_then(Obj::num).unwrap_or(0.001) * 1000.0,
            _ => 1.0,
        };
        let first = pdf
            .get(d, "FirstChar")
            .and_then(|o| o.num())
            .unwrap_or(0.0)
            .max(0.0) as u32;
        for (k, w) in pdf.list(pdf.get(d, "Widths")).iter().enumerate() {
            if let Some(w) = w.num() {
                f.widths.insert(first + k as u32, w * scale);
            }
        }
        f.simple = match &encoding {
            Some(Obj::Name(n)) => base_table(n),
            Some(Obj::Dict(e)) => {
                let base = pdf
                    .get(e, "BaseEncoding")
                    .and_then(|o| o.name().map(str::to_owned))
                    .unwrap_or_default();
                let mut t = base_table(&base);
                let mut code = 0usize;
                for o in pdf.list(pdf.get(e, "Differences")) {
                    match o {
                        Obj::Num(n) => code = n.max(0.0) as usize,
                        Obj::Name(n) => {
                            if code < 256 {
                                // A name that means nothing here is not the letter of the plain table.
                                t[code] = glyph(&n).or_else(|| {
                                    if n == ".notdef" {
                                        None
                                    } else {
                                        Some("\u{fffd}".into())
                                    }
                                });
                            }
                            code += 1;
                        }
                        _ => {}
                    }
                }
                t
            }
            _ => base_table(""),
        };
        f
    }

    /// A ToUnicode table: which characters each code stands for.
    fn cmap(&mut self, data: &[u8]) {
        let mut lex = Lex { b: data, i: 0 };
        let mut held: Vec<Obj> = Vec::new();
        let dst = |o: &Obj| match o {
            Obj::Str(s) => Some(utf16be(s)),
            Obj::Name(n) => glyph(n),
            _ => None,
        };
        while let Some(o) = lex.obj(0) {
            let Obj::Op(op) = o else {
                held.push(o);
                continue;
            };
            match op.as_str() {
                "endcodespacerange" => {
                    for p in held.chunks(2) {
                        if let [Obj::Str(lo), Obj::Str(hi)] = p {
                            self.codes.push((lo.len(), code_of(lo), code_of(hi)));
                        }
                    }
                }
                "endbfchar" => {
                    for p in held.chunks(2) {
                        if let [Obj::Str(c), to] = p {
                            if let Some(t) = dst(to) {
                                self.unicode.insert(code_of(c), t);
                            }
                        }
                    }
                }
                "endbfrange" => {
                    for p in held.chunks(3) {
                        let [Obj::Str(lo), Obj::Str(hi), to] = p else {
                            continue;
                        };
                        let (lo, hi) = (
                            code_of(lo),
                            code_of(hi).min(code_of(lo).saturating_add(70_000)),
                        );
                        match to {
                            Obj::Arr(list) => {
                                for (k, t) in list.iter().enumerate() {
                                    if let Some(t) = dst(t) {
                                        self.unicode.insert(lo + k as u32, t);
                                    }
                                }
                            }
                            Obj::Str(s) if !s.is_empty() => {
                                let text = utf16be(s);
                                let mut head: Vec<char> = text.chars().collect();
                                let Some(last) = head.pop() else { continue };
                                for c in lo..=hi {
                                    if let Some(ch) = char::from_u32(last as u32 + (c - lo)) {
                                        self.unicode.insert(
                                            c,
                                            head.iter().collect::<String>() + &ch.to_string(),
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            held.clear();
        }
    }

    /// (code, how many bytes it took)
    fn next(&self, s: &[u8]) -> (u32, usize) {
        if !self.wide {
            return (u32::from(s[0]), 1);
        }
        for n in 1..=4usize.min(s.len()) {
            let code = code_of(&s[..n]);
            if self
                .codes
                .iter()
                .any(|(len, lo, hi)| *len == n && (*lo..=*hi).contains(&code))
            {
                return (code, n);
            }
        }
        let n = 2.min(s.len());
        (code_of(&s[..n]), n)
    }

    fn text(&self, code: u32) -> Option<String> {
        if let Some(t) = self.unicode.get(&code) {
            return Some(t.clone());
        }
        if self.wide {
            return if self.utf16 {
                char::from_u32(code).map(String::from)
            } else {
                None
            };
        }
        self.simple.get(code as usize).cloned().flatten()
    }
}

// ── Pages ────────────────────────────────────────────────────────────────────

type M = [f64; 6];
const ONE: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mul(a: &M, b: &M) -> M {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

struct Span {
    /// Along the line and across it, whichever way the text runs.
    from: f64,
    to: f64,
    across: f64,
    way: (f64, f64),
    size: f64,
    text: String,
}

#[derive(Clone)]
struct State {
    ctm: M,
    font: Option<std::rc::Rc<Font>>,
    size: f64,
    leading: f64,
    char_gap: f64,
    word_gap: f64,
    stretch: f64,
    rise: f64,
}

struct Reader<'a, 'b> {
    pdf: &'a Pdf<'b>,
    fonts: HashMap<String, std::rc::Rc<Font>>,
    spans: Vec<Span>,
    unreadable: usize,
    readable: usize,
    pictures: usize,
    /// The largest photo on the page: in a scan, the page itself.
    photo: Option<(f64, usize, usize)>,
    /// Inside text whose real wording the file states separately ("ActualText").
    covered: bool,
    cover: Option<Span>,
    until: Instant,
}

impl Reader<'_, '_> {
    fn font(&mut self, res: &Dict, name: &str) -> Option<std::rc::Rc<Font>> {
        let fonts = self.pdf.get_dict(res, "Font")?;
        let entry = fonts.get(name)?;
        let key = match entry {
            Obj::Ref(r) => format!("r{r}"),
            o => format!("{o:?}"),
        };
        if let Some(f) = self.fonts.get(&key) {
            return Some(f.clone());
        }
        let f = std::rc::Rc::new(Font::load(self.pdf, self.pdf.resolve(entry)?.dict()?));
        self.fonts.insert(key, f.clone());
        Some(f)
    }

    fn show(&mut self, st: &State, tm: &mut M, s: &[u8]) {
        let Some(font) = st.font.clone() else { return };
        let place = |tm: &M| {
            let t = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, st.rise], tm);
            mul(&t, &st.ctm)
        };
        let start = place(tm);
        let mut text = String::new();
        let mut i = 0;
        while i < s.len() {
            let (code, n) = font.next(&s[i..]);
            i += n.max(1);
            match font.text(code) {
                _ if self.covered => {}
                Some(t) => {
                    self.readable += 1;
                    for c in t.chars() {
                        match c {
                            // Joined letters are written out, or a search for "configure" misses them.
                            '\u{fb00}' => text.push_str("ff"),
                            '\u{fb01}' => text.push_str("fi"),
                            '\u{fb02}' => text.push_str("fl"),
                            '\u{fb03}' => text.push_str("ffi"),
                            '\u{fb04}' => text.push_str("ffl"),
                            '\u{fb05}' | '\u{fb06}' => text.push_str("st"),
                            '\u{ad}' | '\u{200b}' | '\u{feff}' => {}
                            c if c.is_control() && c != '\t' => {}
                            c => text.push(c),
                        }
                    }
                }
                None => self.unreadable += 1,
            }
            let w = font
                .widths
                .get(&code)
                .copied()
                .unwrap_or(font.default_width);
            let gap = st.char_gap
                + if n == 1 && code == 32 {
                    st.word_gap
                } else {
                    0.0
                };
            let dx = (w / 1000.0 * st.size + gap) * st.stretch;
            *tm = mul(&[1.0, 0.0, 0.0, 1.0, dx, 0.0], tm);
        }
        if text.is_empty() && !self.covered {
            return;
        }
        let end = place(tm);
        let len = start[0].hypot(start[1]).max(1e-9);
        let way = (start[0] / len, start[1] / len);
        let along = |m: &M| m[4] * way.0 + m[5] * way.1;
        let span = Span {
            from: along(&start),
            to: along(&end),
            across: -start[4] * way.1 + start[5] * way.0,
            way,
            size: (st.size.abs() * start[2].hypot(start[3])).max(0.5),
            text,
        };
        if !self.covered {
            self.spans.push(span);
        } else if let Some(c) = &mut self.cover {
            c.from = c.from.min(span.from);
            c.to = c.to.max(span.to);
        } else {
            self.cover = Some(span);
        }
    }

    /// The wording a marked piece of text states for itself.
    fn stated(&self, res: &Dict, args: &[Obj]) -> Option<String> {
        let d = match args.get(1)? {
            Obj::Dict(d) => d.clone(),
            Obj::Name(n) => {
                let props = self.pdf.get_dict(res, "Properties")?;
                self.pdf.get_dict(&props, n)?
            }
            _ => return None,
        };
        match self.pdf.get(&d, "ActualText")? {
            Obj::Str(s) if s.starts_with(&[0xFE, 0xFF]) => Some(utf16be(&s[2..])),
            Obj::Str(s) => Some(s.iter().map(|c| char::from(*c)).collect()),
            _ => None,
        }
    }

    fn content(&mut self, data: &[u8], res: &Dict, ctm: M, depth: usize) {
        let mut lex = Lex { b: data, i: 0 };
        let mut st = State {
            ctm,
            font: None,
            size: 1.0,
            leading: 0.0,
            char_gap: 0.0,
            word_gap: 0.0,
            stretch: 1.0,
            rise: 0.0,
        };
        let mut kept: Vec<State> = Vec::new();
        let (mut tm, mut line) = (ONE, ONE);
        let mut args: Vec<Obj> = Vec::new();
        let mut marks: Vec<Option<String>> = Vec::new();
        let mut ops = 0usize;
        while let Some(o) = lex.obj(0) {
            let Obj::Op(op) = o else {
                if args.len() < 64 {
                    args.push(o);
                }
                continue;
            };
            ops += 1;
            if ops.is_multiple_of(2048) && Instant::now() > self.until {
                return;
            }
            let n = |k: usize| args.get(k).and_then(Obj::num).unwrap_or(0.0);
            match op.as_str() {
                "q" if kept.len() < 200 => kept.push(st.clone()),
                "Q" => {
                    if let Some(s) = kept.pop() {
                        st = s;
                    }
                }
                "cm" => st.ctm = mul(&[n(0), n(1), n(2), n(3), n(4), n(5)], &st.ctm),
                "BT" => (tm, line) = (ONE, ONE),
                "Tf" => {
                    if let Some(name) = args.first().and_then(Obj::name).map(str::to_owned) {
                        st.font = self.font(res, &name);
                    }
                    st.size = n(1);
                }
                "Tc" => st.char_gap = n(0),
                "Tw" => st.word_gap = n(0),
                "Tz" => st.stretch = n(0) / 100.0,
                "TL" => st.leading = n(0),
                "Ts" => st.rise = n(0),
                "Td" | "TD" => {
                    if op == "TD" {
                        st.leading = -n(1);
                    }
                    line = mul(&[1.0, 0.0, 0.0, 1.0, n(0), n(1)], &line);
                    tm = line;
                }
                "Tm" => {
                    line = [n(0), n(1), n(2), n(3), n(4), n(5)];
                    tm = line;
                }
                "T*" | "'" | "\"" => {
                    if op == "\"" {
                        st.word_gap = n(0);
                        st.char_gap = n(1);
                    }
                    line = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -st.leading], &line);
                    tm = line;
                    if let Some(Obj::Str(s)) = args.last() {
                        self.show(&st, &mut tm, s);
                    }
                }
                "Tj" => {
                    if let Some(Obj::Str(s)) = args.last() {
                        self.show(&st, &mut tm, s);
                    }
                }
                "TJ" => {
                    if let Some(Obj::Arr(list)) = args.last() {
                        for e in list {
                            match e {
                                Obj::Str(s) => self.show(&st, &mut tm, s),
                                Obj::Num(k) => {
                                    tm = mul(
                                        &[
                                            1.0,
                                            0.0,
                                            0.0,
                                            1.0,
                                            -k / 1000.0 * st.size * st.stretch,
                                            0.0,
                                        ],
                                        &tm,
                                    )
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "Do" if depth < 8 => {
                    if let Some(name) = args.first().and_then(Obj::name) {
                        let x = self
                            .pdf
                            .get_dict(res, "XObject")
                            .and_then(|x| x.get(name).cloned())
                            .and_then(|o| self.pdf.resolve(&o));
                        if let Some(Obj::Stream(d, s, e)) = x {
                            match self.pdf.get(&d, "Subtype").as_ref().and_then(Obj::name) {
                                Some("Form") => {
                                    let m = match self.pdf.get(&d, "Matrix") {
                                        Some(Obj::Arr(a)) if a.len() == 6 => {
                                            let v: Vec<f64> =
                                                a.iter().map(|o| o.num().unwrap_or(0.0)).collect();
                                            [v[0], v[1], v[2], v[3], v[4], v[5]]
                                        }
                                        _ => ONE,
                                    };
                                    let inner = self
                                        .pdf
                                        .get_dict(&d, "Resources")
                                        .unwrap_or_else(|| res.clone());
                                    let data = self.pdf.decode(&d, &self.pdf.b[s..e]);
                                    self.content(&data, &inner, mul(&m, &st.ctm), depth + 1);
                                }
                                Some("Image") => {
                                    self.pictures += 1;
                                    let side = |k: &str| {
                                        self.pdf.get(&d, k).and_then(|o| o.num()).unwrap_or(0.0)
                                    };
                                    let area = side("Width") * side("Height");
                                    let jpeg = matches!(self.pdf.list(self.pdf.get(&d, "Filter")).as_slice(), [Obj::Name(n)] if n == "DCTDecode" || n == "DCT");
                                    if jpeg && area > self.photo.map_or(0.0, |p| p.0) {
                                        self.photo = Some((area, s, e));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "BMC" => marks.push(None),
                "BDC" => {
                    let said = if self.covered {
                        None
                    } else {
                        self.stated(res, &args)
                    };
                    if said.is_some() {
                        self.covered = true;
                        self.cover = None;
                    }
                    marks.push(said);
                }
                "EMC" => {
                    if let Some(Some(said)) = marks.pop() {
                        self.covered = false;
                        if let Some(mut span) = self.cover.take() {
                            self.readable += 1;
                            span.text = said.chars().filter(|c| !c.is_control()).collect();
                            self.spans.push(span);
                        }
                    }
                }
                "BI" => {
                    // A picture inside the page: skip its bytes.
                    let mut k = lex.i;
                    while k + 2 <= data.len() {
                        if &data[k..k + 2] == b"EI"
                            && k > 0
                            && white(data[k - 1])
                            && data.get(k + 2).is_none_or(|c| white(*c))
                        {
                            break;
                        }
                        k += 1;
                    }
                    lex.i = (k + 2).min(data.len());
                    self.pictures += 1;
                }
                _ => {}
            }
            args.clear();
        }
        if marks.iter().any(Option::is_some) {
            self.covered = false;
        }
    }
}

/// Spans in the order they were drawn, put back into lines.
fn lines(mut spans: Vec<Span>) -> String {
    // Some programs draw a page from the bottom up, or in no order at all.
    let (mut up, mut moves) = (0usize, 0usize);
    for w in spans.windows(2) {
        let step = w[1].across - w[0].across;
        if step.abs() > w[0].size * 0.6 && w[0].way == w[1].way {
            moves += 1;
            up += usize::from(step > 0.0);
        }
    }
    if moves >= 6 && up * 5 > moves * 2 {
        spans.sort_by(|a, b| {
            let row = |s: &Span| (-s.across / 3.0).round() as i64;
            row(a).cmp(&row(b)).then(a.from.total_cmp(&b.from))
        });
    }
    let mut out = String::new();
    let mut prev: Option<&Span> = None;
    for s in &spans {
        if let Some(p) = prev {
            let size = p.size.max(s.size);
            let same_way = (p.way.0 - s.way.0).abs() < 0.05 && (p.way.1 - s.way.1).abs() < 0.05;
            let drop = (s.across - p.across).abs();
            let gap = s.from - p.to;
            // Bold made by drawing the same words twice, a hair apart.
            if same_way
                && drop < size * 0.1
                && (s.from - p.from).abs() < size * 0.1
                && s.text == p.text
            {
                continue;
            }
            if !same_way || drop > size * 0.45 || gap < -size * 1.5 {
                let text = out.trim_end_matches(' ').len();
                out.truncate(text);
                out.push_str(if same_way && drop > size * 1.9 {
                    "\n\n"
                } else {
                    "\n"
                });
            } else if gap > size * 1.2 {
                out.push_str(" | ");
            } else if gap > size * 0.15
                && !out.ends_with(char::is_whitespace)
                && !s.text.starts_with(char::is_whitespace)
            {
                out.push(' ');
            }
        }
        out.push_str(&s.text);
        prev = Some(s);
    }
    let mut clean = String::with_capacity(out.len());
    let mut blank = 0;
    for l in out.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        let l = l.trim_matches(|c| c == '|' || c == ' ').to_owned();
        blank = if l.is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            clean.push_str(&l);
            clean.push('\n');
        }
    }
    clean.trim().to_owned()
}

pub struct PdfText {
    pub pages: Vec<String>,
    /// Pages that hold pictures and no text: a scan.
    pub scanned: usize,
    /// Their pictures (JPEG), by page number from 0.
    pub scans: Vec<(usize, Vec<u8>)>,
    /// Some of its letters have no meaning recorded in the file.
    pub garbled: bool,
    /// Stopped before the end (a very large file).
    pub cut: bool,
}

pub fn read(bytes: &[u8]) -> Result<PdfText> {
    let pdf = Pdf::open(bytes)?;
    let pages = pdf.pages();
    if pages.is_empty() {
        bail!("no pages could be found in this PDF; it is probably damaged");
    }
    let until = Instant::now() + TIME;
    let mut fonts = HashMap::new();
    let mut out = PdfText {
        pages: Vec::new(),
        scanned: 0,
        scans: Vec::new(),
        garbled: false,
        cut: pages.len() >= MAX_PAGES,
    };
    let (mut bad, mut good) = (0usize, 0usize);
    for (page, res) in &pages {
        if Instant::now() > until {
            out.cut = true;
            break;
        }
        let mut r = Reader {
            pdf: &pdf,
            fonts,
            spans: Vec::new(),
            unreadable: 0,
            readable: 0,
            pictures: 0,
            photo: None,
            covered: false,
            cover: None,
            until,
        };
        let data = page
            .get("Contents")
            .map(|c| pdf.stream(c))
            .unwrap_or_default();
        r.content(&data, res, ONE, 0);
        bad += r.unreadable;
        good += r.readable;
        let text = lines(std::mem::take(&mut r.spans));
        if text.is_empty() && r.pictures > 0 {
            out.scanned += 1;
            if let Some((_, s, e)) = r.photo.filter(|_| out.scans.len() < MAX_SCANS) {
                out.scans.push((out.pages.len(), bytes[s..e].to_vec()));
            }
        }
        fonts = r.fonts;
        out.pages.push(text);
    }
    out.garbled = bad > 20 && bad * 5 > good;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(objects: &[&str]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        for (i, o) in objects.iter().enumerate() {
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        out.extend(b"trailer << /Root 1 0 R >>\n%%EOF");
        out
    }

    fn page(content: &str) -> Vec<u8> {
        pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 5 0 R >> >> >>",
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
            &format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        ])
    }

    #[test]
    fn lines_words_and_columns() {
        let t = read(&page("BT /F1 10 Tf 72 700 Td (Total) Tj 100 0 Td (\\2445,000) Tj -100 -14 Td [(He) -20 (llo) -300 (world)] TJ 0 -40 Td (Next \\(part\\)) Tj ET")).unwrap();
        assert_eq!(t.pages.len(), 1);
        assert_eq!(t.pages[0], "Total | ¤5,000\nHello world\n\nNext (part)");
        assert!(!t.garbled && t.scanned == 0);
    }

    #[test]
    fn stated_wording_replaces_the_glyphs() {
        let t = read(&page("BT /F1 10 Tf 72 700 Td (con) Tj /Span <</ActualText <FEFF00660069>>> BDC (\\001) Tj EMC (guring) Tj ET")).unwrap();
        assert_eq!(t.pages[0], "configuring");
        let t = read(&page("BT /F1 10 Tf 72 700 Td /Span <</ActualText (note)>> BDC (xx) Tj (yy) Tj EMC 0 -20 Td (next) Tj ET")).unwrap();
        assert_eq!(t.pages[0], "note\n\nnext");
    }

    #[test]
    fn packed_streams_and_tables_of_letters() {
        use std::io::Write;
        let squeeze = |s: &str| {
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(s.as_bytes()).unwrap();
            e.finish().unwrap()
        };
        let cmap = squeeze("1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfchar <0001> <0928> <0002> <092E0938> endbfchar 1 beginbfrange <0010> <0012> <0061> endbfrange");
        let body = squeeze("BT /F 12 Tf 50 700 Td <00010002> Tj 0 -20 Td <001000110012> Tj ET");
        let mut b = b"%PDF-1.5\n".to_vec();
        b.extend(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj 2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj ");
        b.extend(b"3 0 obj << /Type /Page /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >> endobj ");
        for (n, s) in [(4, &body), (6, &cmap)] {
            b.extend(
                format!(
                    "{n} 0 obj << /Filter /FlateDecode /Length {} >> stream\n",
                    s.len()
                )
                .bytes(),
            );
            b.extend(s);
            b.extend(b"\nendstream endobj ");
        }
        b.extend(b"5 0 obj << /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 6 0 R /DescendantFonts [<< /W [1 [500 500]] >>] >> endobj trailer << /Root 1 0 R >>");
        assert_eq!(read(&b).unwrap().pages[0], "नमस\nabc");
    }

    #[test]
    fn says_what_it_cannot_read() {
        assert!(read(b"hello")
            .err()
            .unwrap()
            .to_string()
            .contains("not a PDF"));
        let mut locked = page("BT ET");
        locked.extend(b"\ntrailer << /Root 1 0 R /Encrypt 9 0 R >>");
        assert!(read(&locked).err().unwrap().to_string().contains("locked"));
        // Never panics on rubbish.
        let good = page("BT /F1 10 Tf 72 700 Td (Total) Tj ET");
        for cut in (0..good.len()).step_by(7) {
            let _ = read(&good[..cut]);
        }
        let mut x: u32 = 7;
        for _ in 0..400 {
            let mut b = good.clone();
            for _ in 0..6 {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let at = (x >> 8) as usize % b.len();
                b[at] = (x >> 3) as u8;
            }
            let _ = read(&b);
        }
    }
}
