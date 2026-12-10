// Copyright 2011 the V8 project authors. All rights reserved.
// Rust adaptation of the retained V8 date parser. BSD-3-Clause; see LICENSE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    End,
    Number,
    Symbol,
    White,
    Unknown,
    Invalid,
    Month,
    Zone,
    Separator,
    AmPm,
    BadWord,
}
#[derive(Clone, Copy, Debug)]
struct Token {
    kind: Kind,
    n: i32,
    len: usize,
}
impl Token {
    fn symbol(self, c: char) -> bool {
        self.kind == Kind::Symbol && self.n == c as i32
    }
    fn number(self) -> Option<i32> {
        (self.kind == Kind::Number).then_some(self.n)
    }
    fn fixed(self, len: usize) -> bool {
        self.kind == Kind::Number && self.len == len
    }
    fn sign(self) -> bool {
        self.symbol('+') || self.symbol('-')
    }
    fn z(self) -> bool {
        self.kind == Kind::Zone && self.n == 0 && self.len == 1
    }
}
fn space(c: u16) -> bool {
    matches!(
        c,
        9 | 11 | 12 | 32 | 160 | 0x1680 | 0x2000..=0x200a | 0x202f | 0x205f | 0x3000 | 0xfeff
    )
}
fn line(c: u16) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}
fn token(kind: Kind, n: i32, len: usize) -> Token {
    Token { kind, n, len }
}
struct Scanner {
    input: Vec<u16>,
    at: usize,
    next: Token,
}
impl Scanner {
    fn new(s: &str) -> Self {
        let mut v = Self {
            input: s.encode_utf16().collect(),
            at: 0,
            next: token(Kind::End, 0, 0),
        };
        v.next = v.scan();
        v
    }
    fn current(&self) -> u16 {
        self.input.get(self.at).copied().unwrap_or(0)
    }
    fn scan(&mut self) -> Token {
        let c = self.current();
        if c == 0 {
            return token(Kind::End, 0, 0);
        }
        let start = self.at;
        if (48..=57).contains(&c) {
            while self.current() == 48 {
                self.at += 1;
            }
            let mut n = 0;
            let mut digits = 0;
            while (48..=57).contains(&self.current()) {
                if digits < 9 {
                    n = n * 10 + (self.current() - 48) as i32;
                }
                digits += 1;
                self.at += 1;
            }
            return token(Kind::Number, n, self.at - start);
        }
        if matches!(c, 58 | 45 | 43 | 46 | 41) {
            self.at += 1;
            return token(Kind::Symbol, c as i32, 1);
        }
        if c >= 65 && !space(c) {
            let mut prefix = [0; 3];
            while self.current() >= 65 && !space(self.current()) {
                let i = self.at - start;
                if i < 3 {
                    let c = self.current();
                    prefix[i] = if (65..=90).contains(&c) { c + 32 } else { c };
                }
                self.at += 1;
            }
            let len = self.at - start;
            let entries = [
                ("jan", Kind::Month, 1),
                ("feb", Kind::Month, 2),
                ("mar", Kind::Month, 3),
                ("apr", Kind::Month, 4),
                ("may", Kind::Month, 5),
                ("jun", Kind::Month, 6),
                ("jul", Kind::Month, 7),
                ("aug", Kind::Month, 8),
                ("sep", Kind::Month, 9),
                ("oct", Kind::Month, 10),
                ("nov", Kind::Month, 11),
                ("dec", Kind::Month, 12),
                ("am", Kind::AmPm, 0),
                ("pm", Kind::AmPm, 12),
                ("ut", Kind::Zone, 0),
                ("utc", Kind::Zone, 0),
                ("z", Kind::Zone, 0),
                ("gmt", Kind::Zone, 0),
                ("cdt", Kind::Zone, -5),
                ("cst", Kind::Zone, -6),
                ("edt", Kind::Zone, -4),
                ("est", Kind::Zone, -5),
                ("mdt", Kind::Zone, -6),
                ("mst", Kind::Zone, -7),
                ("pdt", Kind::Zone, -7),
                ("pst", Kind::Zone, -8),
                ("t", Kind::Separator, 0),
            ];
            for (word, kind, n) in entries {
                let mut wanted = [0; 3];
                for (i, b) in word.bytes().enumerate() {
                    wanted[i] = b as u16;
                }
                if prefix == wanted && (len <= 3 || kind == Kind::Month) {
                    return token(kind, n, len);
                }
            }
            return token(Kind::BadWord, 0, len);
        }
        if space(c) || line(c) {
            self.at += 1;
            return token(Kind::White, 0, 1);
        }
        if c == 40 {
            let mut balance = 0;
            loop {
                match self.current() {
                    40 => balance += 1,
                    41 => balance -= 1,
                    _ => {}
                }
                self.at += 1;
                if balance <= 0 || self.current() == 0 {
                    break;
                }
            }
            return token(Kind::Unknown, 0, 1);
        }
        self.at += 1;
        token(Kind::Unknown, 0, 1)
    }
    fn take(&mut self) -> Token {
        let result = self.next;
        self.next = self.scan();
        result
    }
    fn skip(&mut self, c: char) -> bool {
        if self.next.symbol(c) {
            self.take();
            true
        } else {
            false
        }
    }
}
#[derive(Default)]
struct Day {
    values: Vec<i32>,
    named: Option<i32>,
    iso: bool,
}
impl Day {
    fn add(&mut self, n: i32) -> bool {
        if self.values.len() == 3 {
            return false;
        }
        self.values.push(n);
        true
    }
    fn finish(&mut self) -> Option<(i32, i32, i32)> {
        if self.values.is_empty() {
            return None;
        }
        while self.values.len() < 3 {
            self.values.push(1);
        }
        let (mut y, m, d) = if let Some(m) = self.named {
            if self.values.len() == 1 {
                (0, m, self.values[0])
            } else if !(1..=31).contains(&self.values[0]) {
                (self.values[0], m, self.values[1])
            } else {
                (self.values[1], m, self.values[0])
            }
        } else if self.iso || self.values.len() == 3 && !(1..=31).contains(&self.values[0]) {
            (self.values[0], self.values[1], self.values[2])
        } else {
            (
                if self.values.len() == 3 {
                    self.values[2]
                } else {
                    0
                },
                self.values[0],
                self.values[1],
            )
        };
        if !self.iso {
            if (0..=49).contains(&y) {
                y += 2000;
            } else if (50..=99).contains(&y) {
                y += 1900;
            }
        }
        ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
    }
}
#[derive(Default)]
struct Clock {
    v: Vec<i32>,
    half: Option<i32>,
}
impl Clock {
    fn add(&mut self, n: i32) -> bool {
        if self.v.len() == 4 {
            return false;
        }
        self.v.push(n);
        true
    }
    fn expecting(&self, n: i32) -> bool {
        match self.v.len() {
            1 | 2 => (0..=59).contains(&n),
            3 => (0..=999).contains(&n),
            _ => false,
        }
    }
    fn final_value(&mut self, n: i32) {
        if self.add(n) {
            while self.v.len() < 4 {
                self.v.push(0);
            }
        }
    }
    fn finish(&mut self) -> Option<[i32; 4]> {
        while self.v.len() < 4 {
            self.v.push(0);
        }
        if let Some(half) = self.half {
            if !(0..=12).contains(&self.v[0]) {
                return None;
            }
            self.v[0] = self.v[0] % 12 + half;
        }
        let [h, m, s, ms] = self.v[..].try_into().ok()?;
        ((0..=23).contains(&h)
            && (0..=59).contains(&m)
            && (0..=59).contains(&s)
            && (0..=999).contains(&ms)
            || h == 24 && m == 0 && s == 0 && ms == 0)
            .then_some([h, m, s, ms])
    }
}
#[derive(Default)]
struct Zone {
    sign: Option<i32>,
    hour: Option<i32>,
    minute: Option<i32>,
}
impl Zone {
    fn set(&mut self, n: i32) {
        self.sign = Some(if n < 0 { -1 } else { 1 });
        self.hour = Some(n.abs());
        self.minute = Some(0);
    }
    fn expecting(&self, n: i32) -> bool {
        self.hour.is_some() && self.minute.is_none() && (0..=59).contains(&n)
    }
    fn utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }
    fn finish(&self) -> Option<Option<i32>> {
        match self.sign {
            None => Some(None),
            Some(sign) => self
                .hour
                .unwrap_or(0)
                .checked_mul(3600)?
                .checked_add(self.minute.unwrap_or(0) * 60)
                .and_then(|v| v.checked_mul(sign))
                .map(Some),
        }
    }
}
fn millis(t: Token) -> i32 {
    if t.len < 3 {
        t.n * if t.len == 1 { 100 } else { 10 }
    } else {
        t.n / 10_i32.pow(t.len.min(9) as u32 - 3)
    }
}
fn iso(s: &mut Scanner, d: &mut Day, t: &mut Clock, z: &mut Zone) -> Token {
    let invalid = token(Kind::Invalid, 0, 0);
    if s.next.sign() {
        let sign = s.take();
        if !s.next.fixed(6) {
            return sign;
        }
        let y = s.take().n;
        if sign.symbol('-') && y == 0 {
            return sign;
        }
        d.add(if sign.symbol('-') { -y } else { y });
    } else if s.next.fixed(4) {
        d.add(s.take().n);
    } else {
        return s.take();
    }
    if s.skip('-') {
        if !s.next.fixed(2) || !(1..=12).contains(&s.next.n) {
            return s.take();
        }
        d.add(s.take().n);
        if s.skip('-') {
            if !s.next.fixed(2) || !(1..=31).contains(&s.next.n) {
                return s.take();
            }
            d.add(s.take().n);
        }
    }
    if s.next.kind != Kind::Separator {
        if s.next.kind != Kind::End {
            return s.take();
        }
    } else {
        s.take();
        if !s.next.fixed(2) || !(0..=24).contains(&s.next.n) {
            return invalid;
        }
        let day_end = s.next.n == 24;
        t.add(s.take().n);
        if !s.skip(':')
            || !s.next.fixed(2)
            || !(0..=59).contains(&s.next.n)
            || day_end && s.next.n > 0
        {
            return invalid;
        }
        t.add(s.take().n);
        if s.skip(':') {
            if !s.next.fixed(2) || !(0..=59).contains(&s.next.n) || day_end && s.next.n > 0 {
                return invalid;
            }
            t.add(s.take().n);
            if s.skip('.') {
                if s.next.kind != Kind::Number || day_end && s.next.n > 0 {
                    return invalid;
                }
                t.add(millis(s.take()));
            }
        }
        if s.next.z() {
            s.take();
            z.set(0);
        } else if s.next.sign() {
            z.sign = Some(if s.take().symbol('+') { 1 } else { -1 });
            if s.next.fixed(4) {
                let hm = s.take().n;
                let h = hm / 100;
                let m = hm % 100;
                if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
                    return invalid;
                }
                z.hour = Some(h);
                z.minute = Some(m);
            } else {
                if !s.next.fixed(2) || !(0..=23).contains(&s.next.n) {
                    return invalid;
                }
                z.hour = Some(s.take().n);
                if !s.skip(':') || !s.next.fixed(2) || !(0..=59).contains(&s.next.n) {
                    return invalid;
                }
                z.minute = Some(s.take().n);
            }
        }
        if s.next.kind != Kind::End {
            return invalid;
        }
    }
    if z.hour.is_none() && t.v.is_empty() {
        z.set(0);
    }
    d.iso = true;
    token(Kind::End, 0, 0)
}
pub(crate) struct Parts {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub millis: i32,
    pub offset: Option<i32>,
}
pub(crate) fn parse(text: &str) -> Option<Parts> {
    let mut s = Scanner::new(text);
    let mut d = Day::default();
    let mut t = Clock::default();
    let mut z = Zone::default();
    let mut item = iso(&mut s, &mut d, &mut t, &mut z);
    if item.kind == Kind::Invalid {
        return None;
    }
    let mut read_number = !d.values.is_empty();
    while item.kind != Kind::End {
        if let Some(n) = item.number() {
            read_number = true;
            if s.skip(':') {
                if s.skip(':') {
                    if !t.v.is_empty() {
                        return None;
                    }
                    t.add(n);
                    t.add(0);
                } else {
                    if !t.add(n) {
                        return None;
                    }
                    s.skip('.');
                }
            } else if s.skip('.') && t.expecting(n) {
                t.add(n);
                if s.next.kind != Kind::Number {
                    return None;
                }
                t.final_value(millis(s.take()));
            } else if z.expecting(n) {
                z.minute = Some(n);
            } else if t.expecting(n) {
                t.final_value(n);
                let p = s.next;
                if p.kind != Kind::End && p.kind != Kind::White && !p.z() && !p.sign() {
                    return None;
                }
            } else {
                if !d.add(n) {
                    return None;
                }
                s.skip('-');
            }
        } else if matches!(
            item.kind,
            Kind::Month | Kind::Zone | Kind::Separator | Kind::AmPm | Kind::BadWord
        ) {
            if item.kind == Kind::AmPm && !t.v.is_empty() {
                t.half = Some(item.n);
            } else if item.kind == Kind::Month {
                d.named = Some(item.n);
                s.skip('-');
            } else if item.kind == Kind::Zone && read_number {
                z.set(item.n);
            } else if read_number || s.next.kind == Kind::Number {
                return None;
            }
        } else if item.sign() && (z.utc() || !t.v.is_empty()) {
            z.sign = Some(if item.symbol('+') { 1 } else { -1 });
            let next = if s.next.kind == Kind::Number {
                s.take()
            } else {
                token(Kind::Number, 0, 0)
            };
            read_number = true;
            if s.next.symbol(':') {
                z.hour = Some(next.n);
                z.minute = None;
            } else if matches!(next.len, 1 | 2) {
                z.hour = Some(next.n);
                z.minute = Some(0);
            } else if matches!(next.len, 3 | 4) {
                z.hour = Some(next.n / 100);
                z.minute = Some(next.n % 100);
            } else {
                return None;
            }
        } else if (item.sign() || item.symbol(')')) && read_number {
            return None;
        }
        item = s.take();
    }
    let (year, month, day) = d.finish()?;
    let [hour, minute, second, millis] = t.finish()?;
    Some(Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        millis,
        offset: z.finish()?,
    })
}
