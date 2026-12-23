//! 二维码编码：字节模式、纠错 M、版本 1–10（最多 213 字节，登录码够用）。同 Friday 的 util/QrCode.cpp 削到只剩用得上的。

/// 版本 1–10、纠错 M：每块几个纠错码字、几块
const ECC: [usize; 11] = [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26];
const BLOCKS: [usize; 11] = [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5];

/// 能放数据和纠错码的字节数（去掉各种功能图形）
fn room(v: usize) -> usize {
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let align = v / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n / 8
}

/// GF(2^8) 里乘，本原多项式 x^8 + x^4 + x^3 + x^2 + 1
fn times(x: u8, y: u8) -> u8 {
    (0..8).rev().fold(0u16, |z, i| (z << 1) ^ ((z >> 7) * 0x11D) ^ ((y as u16 >> i & 1) * x as u16)) as u8
}

/// 一块数据的纠错码字（Reed–Solomon 的余数）
fn check(data: &[u8], n: usize) -> Vec<u8> {
    let (mut by, mut root) = (vec![0u8; n], 1u8);
    by[n - 1] = 1;
    for _ in 0..n {
        for j in 0..n {
            by[j] = times(by[j], root) ^ by.get(j + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut rest = vec![0u8; n];
    for b in data {
        let k = b ^ rest.remove(0);
        rest.push(0);
        rest.iter_mut().zip(&by).for_each(|(r, d)| *r ^= times(*d, k));
    }
    rest
}

struct Grid {
    n: usize,
    dark: Vec<Vec<bool>>,
    /// 功能图形占着的，不放数据、不加掩码
    kept: Vec<Vec<bool>>,
}

impl Grid {
    fn put(&mut self, x: usize, y: usize, dark: bool) {
        (self.dark[y][x], self.kept[y][x]) = (dark, true);
    }

    /// 定位（半径 4，含白边）、对齐（半径 2）的方圈
    fn rings(&mut self, x: usize, y: usize, r: i32, light: &[i32]) {
        for (dy, dx) in (-r..=r).flat_map(|dy| (-r..=r).map(move |dx| (dy, dx))) {
            let (a, b) = (x as i32 + dx, y as i32 + dy);
            if (0..self.n as i32).contains(&a) && (0..self.n as i32).contains(&b) {
                self.put(a as usize, b as usize, !light.contains(&dx.abs().max(dy.abs())));
            }
        }
    }

    fn fixed(&mut self, v: usize) {
        let n = self.n;
        for i in 0..n {
            self.put(6, i, i % 2 == 0);
            self.put(i, 6, i % 2 == 0);
        }
        for (x, y) in [(3, 3), (n - 4, 3), (3, n - 4)] {
            self.rings(x, y, 4, &[2, 4]);
        }
        if v > 1 {
            let mut at = vec![6];
            let (count, step) = (v / 7 + 2, (v * 4 + (v / 7 + 2) * 2 + 1) / ((v / 7 + 2) * 2 - 2) * 2);
            at.extend((0..count - 1).rev().map(|i| n - 7 - i * step));
            for (i, y) in at.iter().enumerate() {
                for (j, x) in at.iter().enumerate() {
                    // 和三个定位图形叠着的不画
                    if ![(0, 0), (0, count - 1), (count - 1, 0)].contains(&(i, j)) {
                        self.rings(*x, *y, 2, &[1]);
                    }
                }
            }
        }
        self.format(0);
        if v >= 7 {
            let rest = (0..12).fold(v, |r, _| (r << 1) ^ ((r >> 11) * 0x1F25));
            let bits = v << 12 | rest;
            for i in 0..18 {
                let (a, b, dark) = (n - 11 + i % 3, i / 3, bits >> i & 1 == 1);
                self.put(a, b, dark);
                self.put(b, a, dark);
            }
        }
    }

    /// 纠错级别（M 是 0）和掩码写两份
    fn format(&mut self, mask: usize) {
        let (n, rest) = (self.n, (0..10).fold(mask, |r, _| (r << 1) ^ ((r >> 9) * 0x537)));
        let bits = (mask << 10 | rest) ^ 0x5412;
        for i in 0..15 {
            let dark = bits >> i & 1 == 1;
            let (x, y) = match i {
                0..=5 => (8, i),
                6 | 7 => (8, i + 1),
                8 => (7, 8),
                _ => (14 - i, 8),
            };
            self.put(x, y, dark);
            let (x, y) = if i < 8 { (n - 1 - i, 8) } else { (8, n - 15 + i) };
            self.put(x, y, dark);
        }
        self.put(8, n - 8, true);
    }

    fn mask(&mut self, mask: usize) {
        for y in 0..self.n {
            for x in 0..self.n {
                let flip = match mask {
                    0 => (x + y) % 2,
                    1 => y % 2,
                    2 => x % 3,
                    3 => (x + y) % 3,
                    4 => (x / 3 + y / 2) % 2,
                    5 => x * y % 2 + x * y % 3,
                    6 => (x * y % 2 + x * y % 3) % 2,
                    _ => ((x + y) % 2 + x * y % 3) % 2,
                } == 0;
                self.dark[y][x] ^= flip && !self.kept[y][x];
            }
        }
    }

    /// 掩码选得好不好：连着一色的、2×2 一色的、像定位图形的、深浅不匀的都扣分
    fn faults(&self) -> usize {
        let n = self.n;
        let at = |pass: usize, a: usize, b: usize| if pass == 0 { self.dark[a][b] } else { self.dark[b][a] };
        let mut sum = 0;
        for (pass, a) in (0..2).flat_map(|p| (0..n).map(move |a| (p, a))) {
            let line: Vec<bool> = (0..n).map(|b| at(pass, a, b)).collect();
            sum += line.chunk_by(|a, b| a == b).filter(|run| run.len() >= 5).map(|run| run.len() - 2).sum::<usize>();
            // 一头有四格白的 1011101（外面算白的）
            let wide: Vec<bool> = [vec![false; 4], line, vec![false; 4]].concat();
            let look = |w: &[bool]| w[..4].iter().all(|d| !d) && w[4..] == [true, false, true, true, true, false, true];
            sum += wide.windows(11).filter(|w| look(w) || look(&w.iter().rev().copied().collect::<Vec<_>>())).count() * 40;
        }
        for (y, x) in (1..n).flat_map(|y| (1..n).map(move |x| (y, x))) {
            let d = &self.dark;
            sum += 3 * (d[y][x] == d[y - 1][x] && d[y][x] == d[y][x - 1] && d[y][x] == d[y - 1][x - 1]) as usize;
        }
        let dark = self.dark.iter().flatten().filter(|d| **d).count();
        sum + (dark * 20).abs_diff(n * n * 10) / (n * n) * 10
    }
}

/// 一行一行的格子（true 是深的）；太长放不下是 None。mask 只在测试里指定
pub fn encode(data: &[u8], mask: Option<usize>) -> Option<Vec<Vec<bool>>> {
    let v = (1..=10).find(|v| data.len() + if *v < 10 { 2 } else { 3 } <= room(*v) - ECC[*v] * BLOCKS[*v])?;
    // 模式 4 位、长度 8 / 16 位、数据、结束符 4 位：正好都凑成整字节
    let mut bits = vec![4u8];
    let half = |b: u8| [b >> 4, b & 15];
    if v == 10 {
        bits.extend(half((data.len() >> 8) as u8));
    }
    bits.extend(half(data.len() as u8));
    bits.extend(data.iter().flat_map(|b| half(*b)));
    bits.push(0);
    let mut bytes: Vec<u8> = bits.chunks(2).map(|p| p[0] << 4 | p[1]).collect();
    let (total, ecc, blocks) = (room(v), ECC[v], BLOCKS[v]);
    let pads = [0xEC, 0x11].into_iter().cycle().take(total - ecc * blocks - bytes.len());
    bytes.extend(pads);

    // 分块、各自纠错，再一块一个字节地穿插
    let (short, few) = (total / blocks - ecc, blocks - total % blocks);
    let mut parts = Vec::new();
    let mut rest = &bytes[..];
    for i in 0..blocks {
        let (part, after) = rest.split_at(short + (i >= few) as usize);
        parts.push(part);
        rest = after;
    }
    let checks: Vec<Vec<u8>> = parts.iter().map(|p| check(p, ecc)).collect();
    let mut out: Vec<u8> = (0..=short).flat_map(|i| parts.iter().filter_map(move |p| p.get(i).copied())).collect();
    out.extend((0..ecc).flat_map(|i| checks.iter().map(move |c| c[i])));

    let n = v * 4 + 17;
    let mut g = Grid { n, dark: vec![vec![false; n]; n], kept: vec![vec![false; n]; n] };
    g.fixed(v);
    // 从右下角起两列两列地上上下下
    let mut bit = out.iter().flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1));
    for (turn, right) in (1..n).rev().step_by(2).map(|r| if r <= 6 { r - 1 } else { r }).enumerate() {
        for down in 0..n {
            let y = if turn % 2 == 0 { n - 1 - down } else { down };
            for x in [right, right - 1] {
                if !g.kept[y][x] {
                    g.dark[y][x] = bit.next().unwrap_or(false);
                }
            }
        }
    }
    let best = mask.unwrap_or_else(|| {
        (0..8).min_by_key(|m| {
            g.mask(*m);
            g.format(*m);
            let faults = g.faults();
            g.mask(*m);
            faults
        }).unwrap()
    });
    g.mask(best);
    g.format(best);
    Some(g.dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期望的是 Python 的 qrcode 库生成的（Friday 的 tst_qrcode.cpp 里那几份），逐格比
    #[test]
    fn matches_the_reference() {
        let all = include_str!("../tests/qr.txt");
        let mut seen = 0;
        for case in all.split("\n\n").filter(|c| !c.trim().is_empty()) {
            let mut lines = case.trim().lines();
            let (mask, data) = lines.next().unwrap().split_once(' ').unwrap();
            let got: Vec<String> = encode(data.as_bytes(), mask.parse().ok()).unwrap().iter().map(|r| r.iter().map(|d| if *d { '#' } else { '.' }).collect()).collect();
            assert_eq!(got, lines.collect::<Vec<_>>(), "掩码 {mask}，{data}");
            seen += 1;
        }
        assert!(seen > 3, "{seen}");
        assert!(encode(&[b'a'; 213], None).is_some_and(|g| g.len() == 57) && encode(&[b'a'; 214], None).is_none());
    }
}
