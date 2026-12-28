//! JavaScript semantics the TypeScript planner relies on, reproduced exactly
//! so captions, coordinates and request bodies come out byte for byte the
//! same: `Number.prototype.toFixed`, `Math.round`, `Number.prototype.toString`,
//! UTF-16 string slicing, the `\s` whitespace class, and `JSON.stringify`.

/// `Math.round`: halves round toward positive infinity (`Math.round(-2.5)` is -2).
pub(crate) fn round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `Number.prototype.toFixed(digits)` for finite numbers below 1e21.
///
/// JavaScript rounds an exact tie up (away from zero), where Rust's `{:.N}`
/// rounds it to even: `(0.03125).toFixed(4)` is "0.0313", `format!("{:.4}")`
/// gives "0.0312". The digits are taken from an expansion long enough that
/// only a true tie can look like one.
pub(crate) fn to_fixed(x: f64, digits: usize) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() || x.abs() >= 1e21 {
        return to_js_string(x);
    }
    if x < 0.0 {
        return format!("-{}", to_fixed(-x, digits));
    }
    // 60 extra digits: for any double that is not tiny, the distance to a
    // tie at `digits + 1` places is far larger than 10^-(digits + 60).
    let long = format!("{:.*}", digits + 60, x);
    let (int_part, frac) = long.split_once('.').unwrap_or((long.as_str(), ""));
    let mut kept: Vec<u8> = int_part.bytes().chain(frac.bytes().take(digits)).collect();
    let rest = &frac.as_bytes()[digits.min(frac.len())..];
    let round_up = rest.first().is_some_and(|d| *d >= b'5');
    if round_up {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let int_len = kept.len() - digits;
    let mut out = String::with_capacity(kept.len() + 1);
    out.push_str(std::str::from_utf8(&kept[..int_len]).unwrap_or("0"));
    if digits > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&kept[int_len..]).unwrap_or(""));
    }
    out
}

/// `Number(x.toFixed(digits))`.
pub(crate) fn fixed_number(x: f64, digits: usize) -> f64 {
    to_fixed(x, digits).parse().unwrap_or(x)
}

/// `Number.prototype.toString()` (what `JSON.stringify` and template strings print).
pub(crate) fn to_js_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if x < 0.0 {
        return format!("-{}", to_js_string(-x));
    }
    // Rust's `{:e}` prints the shortest digits that round-trip, as JavaScript does.
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exp: i32 = exp.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = exp + 1;
    if k <= n && n <= 21 {
        return format!("{digits}{}", "0".repeat((n - k) as usize));
    }
    if 0 < n && n <= 21 {
        let (a, b) = digits.split_at(n as usize);
        return format!("{a}.{b}");
    }
    if -6 < n && n <= 0 {
        return format!("0.{}{digits}", "0".repeat((-n) as usize));
    }
    let e = n - 1;
    let sign = if e < 0 { '-' } else { '+' };
    if k == 1 {
        format!("{digits}e{sign}{}", e.abs())
    } else {
        format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
    }
}

/// `s.length`: the length in UTF-16 code units.
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `s.slice(0, n)`. A cut through a surrogate pair leaves half of it in
/// JavaScript; a Rust string cannot hold that, so it becomes U+FFFD, which is
/// what any UTF-8 encoder makes of the JavaScript result.
pub(crate) fn slice_utf16(s: &str, n: usize) -> String {
    if utf16_len(s) <= n {
        return s.to_string();
    }
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// `s.slice(0, n)` as UTF-16 code units. Unlike [`slice_utf16`], a cut through
/// a surrogate pair keeps the lone half, so the result compares like the
/// JavaScript string does.
pub(crate) fn slice_utf16_units(s: &str, n: usize) -> Vec<u16> {
    s.encode_utf16().take(n).collect()
}

/// Unicode General_Category=Mark ranges (generated to match JS `/^\p{M}$/u`).
const MARK_RANGES: &[(char, char)] = &[
    ('\u{0300}', '\u{036F}'),
    ('\u{0483}', '\u{0489}'),
    ('\u{0591}', '\u{05BD}'),
    ('\u{05BF}', '\u{05BF}'),
    ('\u{05C1}', '\u{05C2}'),
    ('\u{05C4}', '\u{05C5}'),
    ('\u{05C7}', '\u{05C7}'),
    ('\u{0610}', '\u{061A}'),
    ('\u{064B}', '\u{065F}'),
    ('\u{0670}', '\u{0670}'),
    ('\u{06D6}', '\u{06DC}'),
    ('\u{06DF}', '\u{06E4}'),
    ('\u{06E7}', '\u{06E8}'),
    ('\u{06EA}', '\u{06ED}'),
    ('\u{0711}', '\u{0711}'),
    ('\u{0730}', '\u{074A}'),
    ('\u{07A6}', '\u{07B0}'),
    ('\u{07EB}', '\u{07F3}'),
    ('\u{07FD}', '\u{07FD}'),
    ('\u{0816}', '\u{0819}'),
    ('\u{081B}', '\u{0823}'),
    ('\u{0825}', '\u{0827}'),
    ('\u{0829}', '\u{082D}'),
    ('\u{0859}', '\u{085B}'),
    ('\u{0897}', '\u{089F}'),
    ('\u{08CA}', '\u{08E1}'),
    ('\u{08E3}', '\u{0903}'),
    ('\u{093A}', '\u{093C}'),
    ('\u{093E}', '\u{094F}'),
    ('\u{0951}', '\u{0957}'),
    ('\u{0962}', '\u{0963}'),
    ('\u{0981}', '\u{0983}'),
    ('\u{09BC}', '\u{09BC}'),
    ('\u{09BE}', '\u{09C4}'),
    ('\u{09C7}', '\u{09C8}'),
    ('\u{09CB}', '\u{09CD}'),
    ('\u{09D7}', '\u{09D7}'),
    ('\u{09E2}', '\u{09E3}'),
    ('\u{09FE}', '\u{09FE}'),
    ('\u{0A01}', '\u{0A03}'),
    ('\u{0A3C}', '\u{0A3C}'),
    ('\u{0A3E}', '\u{0A42}'),
    ('\u{0A47}', '\u{0A48}'),
    ('\u{0A4B}', '\u{0A4D}'),
    ('\u{0A51}', '\u{0A51}'),
    ('\u{0A70}', '\u{0A71}'),
    ('\u{0A75}', '\u{0A75}'),
    ('\u{0A81}', '\u{0A83}'),
    ('\u{0ABC}', '\u{0ABC}'),
    ('\u{0ABE}', '\u{0AC5}'),
    ('\u{0AC7}', '\u{0AC9}'),
    ('\u{0ACB}', '\u{0ACD}'),
    ('\u{0AE2}', '\u{0AE3}'),
    ('\u{0AFA}', '\u{0AFF}'),
    ('\u{0B01}', '\u{0B03}'),
    ('\u{0B3C}', '\u{0B3C}'),
    ('\u{0B3E}', '\u{0B44}'),
    ('\u{0B47}', '\u{0B48}'),
    ('\u{0B4B}', '\u{0B4D}'),
    ('\u{0B55}', '\u{0B57}'),
    ('\u{0B62}', '\u{0B63}'),
    ('\u{0B82}', '\u{0B82}'),
    ('\u{0BBE}', '\u{0BC2}'),
    ('\u{0BC6}', '\u{0BC8}'),
    ('\u{0BCA}', '\u{0BCD}'),
    ('\u{0BD7}', '\u{0BD7}'),
    ('\u{0C00}', '\u{0C04}'),
    ('\u{0C3C}', '\u{0C3C}'),
    ('\u{0C3E}', '\u{0C44}'),
    ('\u{0C46}', '\u{0C48}'),
    ('\u{0C4A}', '\u{0C4D}'),
    ('\u{0C55}', '\u{0C56}'),
    ('\u{0C62}', '\u{0C63}'),
    ('\u{0C81}', '\u{0C83}'),
    ('\u{0CBC}', '\u{0CBC}'),
    ('\u{0CBE}', '\u{0CC4}'),
    ('\u{0CC6}', '\u{0CC8}'),
    ('\u{0CCA}', '\u{0CCD}'),
    ('\u{0CD5}', '\u{0CD6}'),
    ('\u{0CE2}', '\u{0CE3}'),
    ('\u{0CF3}', '\u{0CF3}'),
    ('\u{0D00}', '\u{0D03}'),
    ('\u{0D3B}', '\u{0D3C}'),
    ('\u{0D3E}', '\u{0D44}'),
    ('\u{0D46}', '\u{0D48}'),
    ('\u{0D4A}', '\u{0D4D}'),
    ('\u{0D57}', '\u{0D57}'),
    ('\u{0D62}', '\u{0D63}'),
    ('\u{0D81}', '\u{0D83}'),
    ('\u{0DCA}', '\u{0DCA}'),
    ('\u{0DCF}', '\u{0DD4}'),
    ('\u{0DD6}', '\u{0DD6}'),
    ('\u{0DD8}', '\u{0DDF}'),
    ('\u{0DF2}', '\u{0DF3}'),
    ('\u{0E31}', '\u{0E31}'),
    ('\u{0E34}', '\u{0E3A}'),
    ('\u{0E47}', '\u{0E4E}'),
    ('\u{0EB1}', '\u{0EB1}'),
    ('\u{0EB4}', '\u{0EBC}'),
    ('\u{0EC8}', '\u{0ECE}'),
    ('\u{0F18}', '\u{0F19}'),
    ('\u{0F35}', '\u{0F35}'),
    ('\u{0F37}', '\u{0F37}'),
    ('\u{0F39}', '\u{0F39}'),
    ('\u{0F3E}', '\u{0F3F}'),
    ('\u{0F71}', '\u{0F84}'),
    ('\u{0F86}', '\u{0F87}'),
    ('\u{0F8D}', '\u{0F97}'),
    ('\u{0F99}', '\u{0FBC}'),
    ('\u{0FC6}', '\u{0FC6}'),
    ('\u{102B}', '\u{103E}'),
    ('\u{1056}', '\u{1059}'),
    ('\u{105E}', '\u{1060}'),
    ('\u{1062}', '\u{1064}'),
    ('\u{1067}', '\u{106D}'),
    ('\u{1071}', '\u{1074}'),
    ('\u{1082}', '\u{108D}'),
    ('\u{108F}', '\u{108F}'),
    ('\u{109A}', '\u{109D}'),
    ('\u{135D}', '\u{135F}'),
    ('\u{1712}', '\u{1715}'),
    ('\u{1732}', '\u{1734}'),
    ('\u{1752}', '\u{1753}'),
    ('\u{1772}', '\u{1773}'),
    ('\u{17B4}', '\u{17D3}'),
    ('\u{17DD}', '\u{17DD}'),
    ('\u{180B}', '\u{180D}'),
    ('\u{180F}', '\u{180F}'),
    ('\u{1885}', '\u{1886}'),
    ('\u{18A9}', '\u{18A9}'),
    ('\u{1920}', '\u{192B}'),
    ('\u{1930}', '\u{193B}'),
    ('\u{1A17}', '\u{1A1B}'),
    ('\u{1A55}', '\u{1A5E}'),
    ('\u{1A60}', '\u{1A7C}'),
    ('\u{1A7F}', '\u{1A7F}'),
    ('\u{1AB0}', '\u{1ADD}'),
    ('\u{1AE0}', '\u{1AEB}'),
    ('\u{1B00}', '\u{1B04}'),
    ('\u{1B34}', '\u{1B44}'),
    ('\u{1B6B}', '\u{1B73}'),
    ('\u{1B80}', '\u{1B82}'),
    ('\u{1BA1}', '\u{1BAD}'),
    ('\u{1BE6}', '\u{1BF3}'),
    ('\u{1C24}', '\u{1C37}'),
    ('\u{1CD0}', '\u{1CD2}'),
    ('\u{1CD4}', '\u{1CE8}'),
    ('\u{1CED}', '\u{1CED}'),
    ('\u{1CF4}', '\u{1CF4}'),
    ('\u{1CF7}', '\u{1CF9}'),
    ('\u{1DC0}', '\u{1DFF}'),
    ('\u{20D0}', '\u{20F0}'),
    ('\u{2CEF}', '\u{2CF1}'),
    ('\u{2D7F}', '\u{2D7F}'),
    ('\u{2DE0}', '\u{2DFF}'),
    ('\u{302A}', '\u{302F}'),
    ('\u{3099}', '\u{309A}'),
    ('\u{A66F}', '\u{A672}'),
    ('\u{A674}', '\u{A67D}'),
    ('\u{A69E}', '\u{A69F}'),
    ('\u{A6F0}', '\u{A6F1}'),
    ('\u{A802}', '\u{A802}'),
    ('\u{A806}', '\u{A806}'),
    ('\u{A80B}', '\u{A80B}'),
    ('\u{A823}', '\u{A827}'),
    ('\u{A82C}', '\u{A82C}'),
    ('\u{A880}', '\u{A881}'),
    ('\u{A8B4}', '\u{A8C5}'),
    ('\u{A8E0}', '\u{A8F1}'),
    ('\u{A8FF}', '\u{A8FF}'),
    ('\u{A926}', '\u{A92D}'),
    ('\u{A947}', '\u{A953}'),
    ('\u{A980}', '\u{A983}'),
    ('\u{A9B3}', '\u{A9C0}'),
    ('\u{A9E5}', '\u{A9E5}'),
    ('\u{AA29}', '\u{AA36}'),
    ('\u{AA43}', '\u{AA43}'),
    ('\u{AA4C}', '\u{AA4D}'),
    ('\u{AA7B}', '\u{AA7D}'),
    ('\u{AAB0}', '\u{AAB0}'),
    ('\u{AAB2}', '\u{AAB4}'),
    ('\u{AAB7}', '\u{AAB8}'),
    ('\u{AABE}', '\u{AABF}'),
    ('\u{AAC1}', '\u{AAC1}'),
    ('\u{AAEB}', '\u{AAEF}'),
    ('\u{AAF5}', '\u{AAF6}'),
    ('\u{ABE3}', '\u{ABEA}'),
    ('\u{ABEC}', '\u{ABED}'),
    ('\u{FB1E}', '\u{FB1E}'),
    ('\u{FE00}', '\u{FE0F}'),
    ('\u{FE20}', '\u{FE2F}'),
    ('\u{101FD}', '\u{101FD}'),
    ('\u{102E0}', '\u{102E0}'),
    ('\u{10376}', '\u{1037A}'),
    ('\u{10A01}', '\u{10A03}'),
    ('\u{10A05}', '\u{10A06}'),
    ('\u{10A0C}', '\u{10A0F}'),
    ('\u{10A38}', '\u{10A3A}'),
    ('\u{10A3F}', '\u{10A3F}'),
    ('\u{10AE5}', '\u{10AE6}'),
    ('\u{10D24}', '\u{10D27}'),
    ('\u{10D69}', '\u{10D6D}'),
    ('\u{10EAB}', '\u{10EAC}'),
    ('\u{10EFA}', '\u{10EFF}'),
    ('\u{10F46}', '\u{10F50}'),
    ('\u{10F82}', '\u{10F85}'),
    ('\u{11000}', '\u{11002}'),
    ('\u{11038}', '\u{11046}'),
    ('\u{11070}', '\u{11070}'),
    ('\u{11073}', '\u{11074}'),
    ('\u{1107F}', '\u{11082}'),
    ('\u{110B0}', '\u{110BA}'),
    ('\u{110C2}', '\u{110C2}'),
    ('\u{11100}', '\u{11102}'),
    ('\u{11127}', '\u{11134}'),
    ('\u{11145}', '\u{11146}'),
    ('\u{11173}', '\u{11173}'),
    ('\u{11180}', '\u{11182}'),
    ('\u{111B3}', '\u{111C0}'),
    ('\u{111C9}', '\u{111CC}'),
    ('\u{111CE}', '\u{111CF}'),
    ('\u{1122C}', '\u{11237}'),
    ('\u{1123E}', '\u{1123E}'),
    ('\u{11241}', '\u{11241}'),
    ('\u{112DF}', '\u{112EA}'),
    ('\u{11300}', '\u{11303}'),
    ('\u{1133B}', '\u{1133C}'),
    ('\u{1133E}', '\u{11344}'),
    ('\u{11347}', '\u{11348}'),
    ('\u{1134B}', '\u{1134D}'),
    ('\u{11357}', '\u{11357}'),
    ('\u{11362}', '\u{11363}'),
    ('\u{11366}', '\u{1136C}'),
    ('\u{11370}', '\u{11374}'),
    ('\u{113B8}', '\u{113C0}'),
    ('\u{113C2}', '\u{113C2}'),
    ('\u{113C5}', '\u{113C5}'),
    ('\u{113C7}', '\u{113CA}'),
    ('\u{113CC}', '\u{113D0}'),
    ('\u{113D2}', '\u{113D2}'),
    ('\u{113E1}', '\u{113E2}'),
    ('\u{11435}', '\u{11446}'),
    ('\u{1145E}', '\u{1145E}'),
    ('\u{114B0}', '\u{114C3}'),
    ('\u{115AF}', '\u{115B5}'),
    ('\u{115B8}', '\u{115C0}'),
    ('\u{115DC}', '\u{115DD}'),
    ('\u{11630}', '\u{11640}'),
    ('\u{116AB}', '\u{116B7}'),
    ('\u{1171D}', '\u{1172B}'),
    ('\u{1182C}', '\u{1183A}'),
    ('\u{11930}', '\u{11935}'),
    ('\u{11937}', '\u{11938}'),
    ('\u{1193B}', '\u{1193E}'),
    ('\u{11940}', '\u{11940}'),
    ('\u{11942}', '\u{11943}'),
    ('\u{119D1}', '\u{119D7}'),
    ('\u{119DA}', '\u{119E0}'),
    ('\u{119E4}', '\u{119E4}'),
    ('\u{11A01}', '\u{11A0A}'),
    ('\u{11A33}', '\u{11A39}'),
    ('\u{11A3B}', '\u{11A3E}'),
    ('\u{11A47}', '\u{11A47}'),
    ('\u{11A51}', '\u{11A5B}'),
    ('\u{11A8A}', '\u{11A99}'),
    ('\u{11B60}', '\u{11B67}'),
    ('\u{11C2F}', '\u{11C36}'),
    ('\u{11C38}', '\u{11C3F}'),
    ('\u{11C92}', '\u{11CA7}'),
    ('\u{11CA9}', '\u{11CB6}'),
    ('\u{11D31}', '\u{11D36}'),
    ('\u{11D3A}', '\u{11D3A}'),
    ('\u{11D3C}', '\u{11D3D}'),
    ('\u{11D3F}', '\u{11D45}'),
    ('\u{11D47}', '\u{11D47}'),
    ('\u{11D8A}', '\u{11D8E}'),
    ('\u{11D90}', '\u{11D91}'),
    ('\u{11D93}', '\u{11D97}'),
    ('\u{11EF3}', '\u{11EF6}'),
    ('\u{11F00}', '\u{11F01}'),
    ('\u{11F03}', '\u{11F03}'),
    ('\u{11F34}', '\u{11F3A}'),
    ('\u{11F3E}', '\u{11F42}'),
    ('\u{11F5A}', '\u{11F5A}'),
    ('\u{13440}', '\u{13440}'),
    ('\u{13447}', '\u{13455}'),
    ('\u{1611E}', '\u{1612F}'),
    ('\u{16AF0}', '\u{16AF4}'),
    ('\u{16B30}', '\u{16B36}'),
    ('\u{16F4F}', '\u{16F4F}'),
    ('\u{16F51}', '\u{16F87}'),
    ('\u{16F8F}', '\u{16F92}'),
    ('\u{16FE4}', '\u{16FE4}'),
    ('\u{16FF0}', '\u{16FF1}'),
    ('\u{1BC9D}', '\u{1BC9E}'),
    ('\u{1CF00}', '\u{1CF2D}'),
    ('\u{1CF30}', '\u{1CF46}'),
    ('\u{1D165}', '\u{1D169}'),
    ('\u{1D16D}', '\u{1D172}'),
    ('\u{1D17B}', '\u{1D182}'),
    ('\u{1D185}', '\u{1D18B}'),
    ('\u{1D1AA}', '\u{1D1AD}'),
    ('\u{1D242}', '\u{1D244}'),
    ('\u{1DA00}', '\u{1DA36}'),
    ('\u{1DA3B}', '\u{1DA6C}'),
    ('\u{1DA75}', '\u{1DA75}'),
    ('\u{1DA84}', '\u{1DA84}'),
    ('\u{1DA9B}', '\u{1DA9F}'),
    ('\u{1DAA1}', '\u{1DAAF}'),
    ('\u{1E000}', '\u{1E006}'),
    ('\u{1E008}', '\u{1E018}'),
    ('\u{1E01B}', '\u{1E021}'),
    ('\u{1E023}', '\u{1E024}'),
    ('\u{1E026}', '\u{1E02A}'),
    ('\u{1E08F}', '\u{1E08F}'),
    ('\u{1E130}', '\u{1E136}'),
    ('\u{1E2AE}', '\u{1E2AE}'),
    ('\u{1E2EC}', '\u{1E2EF}'),
    ('\u{1E4EC}', '\u{1E4EF}'),
    ('\u{1E5EE}', '\u{1E5EF}'),
    ('\u{1E6E3}', '\u{1E6E3}'),
    ('\u{1E6E6}', '\u{1E6E6}'),
    ('\u{1E6EE}', '\u{1E6EF}'),
    ('\u{1E6F5}', '\u{1E6F5}'),
    ('\u{1E8D0}', '\u{1E8D6}'),
    ('\u{1E944}', '\u{1E94A}'),
    ('\u{E0100}', '\u{E01EF}'),
];

fn is_cluster_joiner(c: char) -> bool {
    c == '\u{200C}'
        || c == '\u{200D}'
        || MARK_RANGES
            .binary_search_by(|&(start, end)| {
                if c < start {
                    std::cmp::Ordering::Greater
                } else if c > end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .is_ok()
}

fn is_virama(c: char) -> bool {
    matches!(
        c,
        '\u{094D}'
            | '\u{09CD}'
            | '\u{0A4D}'
            | '\u{0ACD}'
            | '\u{0B4D}'
            | '\u{0BCD}'
            | '\u{0C4D}'
            | '\u{0CCD}'
            | '\u{0D4D}'
            | '\u{0DCA}'
            | '\u{0E3A}'
            | '\u{0EBA}'
            | '\u{1039}'
            | '\u{17D2}'
    )
}

/// Truncates `s` to at most `n` UTF-16 code units without splitting surrogate
/// pairs, combining marks, ZWJ/ZWNJ sequences, or Indic virama conjuncts.
pub(crate) fn cut_text(s: &str, n: usize) -> String {
    let mut ends: Vec<(usize, char)> = Vec::new();
    let mut units = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if units >= n {
            break;
        }
        ends.push((byte_idx, ch));
        units += ch.len_utf16();
    }
    if units <= n && s.chars().count() == ends.len() {
        return s.to_string();
    }
    let mut kept = ends.len();
    while kept > 0 {
        let next_start = ends.get(kept).map(|&(b, _)| b).unwrap_or_else(|| {
            let (last_b, last_ch) = ends[kept - 1];
            last_b + last_ch.len_utf8()
        });
        if let Some(next_ch) = s[next_start..].chars().next() {
            if is_cluster_joiner(next_ch) {
                kept -= 1;
                continue;
            }
        }
        let prev = ends[kept - 1].1;
        if prev == '\u{200C}' || prev == '\u{200D}' || is_virama(prev) {
            kept -= 1;
            continue;
        }
        break;
    }
    if kept == 0 {
        return String::new();
    }
    let (last_b, last_ch) = ends[kept - 1];
    s[..last_b + last_ch.len_utf8()].to_string()
}

/// The `\s` class of JavaScript regular expressions, which `String.prototype.trim` also uses.
pub(crate) fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.replace(/\s+/g, ' ')`.
pub(crate) fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// A JSON value written the way `JSON.stringify` writes it: keys in insertion
/// order, numbers as JavaScript prints them, no whitespace.
#[derive(Clone, Debug)]
pub(crate) enum Json {
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn obj() -> Self {
        Json::Obj(Vec::new())
    }

    /// Adds a key (builder style).
    pub(crate) fn with(mut self, key: &str, value: Json) -> Self {
        if let Json::Obj(entries) = &mut self {
            entries.push((key.to_string(), value));
        }
        self
    }

    pub(crate) fn write(&self, out: &mut String) {
        match self {
            // JSON.stringify writes non-finite numbers as null.
            Json::Num(n) if !n.is_finite() => out.push_str("null"),
            Json::Num(n) => out.push_str(&to_js_string(*n)),
            Json::Str(s) => write_str(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(entries) => {
                out.push('{');
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_str(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }

    pub(crate) fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }
}

/// A JSON string literal as `JSON.stringify` writes it.
fn write_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_matches_javascript() {
        assert_eq!(to_fixed(0.03125, 4), "0.0313");
        assert_eq!(to_fixed(2.25, 1), "2.3");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(1.0000005, 6), "1.000001");
        assert_eq!(to_fixed(0.1, 1), "0.1");
        assert_eq!(to_fixed(1.45, 1), "1.4"); // 1.45 is stored just below 1.45
        assert_eq!(to_fixed(9.99996, 4), "10.0000");
        assert_eq!(to_fixed(0.0, 4), "0.0000");
        assert_eq!(to_fixed(-0.03125, 4), "-0.0313");
        assert_eq!(to_fixed(2600.0, 1), "2600.0");
    }

    #[test]
    fn number_to_string_matches_javascript() {
        for (x, s) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (2.6, "2.6"),
            (4096.0, "4096"),
            (0.0001, "0.0001"),
            (1e-7, "1e-7"),
            (1.5e-6, "0.0000015"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (-12.5, "-12.5"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(to_js_string(x), s, "{x}");
        }
    }

    #[test]
    fn math_round_rounds_halves_up() {
        assert_eq!(round(2.5), 3.0);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(round(0.49999999999999994), 0.0);
        assert_eq!(round(20223.382), 20223.0);
    }

    #[test]
    fn utf16_slicing_and_whitespace() {
        assert_eq!(slice_utf16("ab\u{1F600}c", 3), "ab\u{FFFD}");
        assert_eq!(slice_utf16("ab\u{1F600}c", 4), "ab\u{1F600}");
        assert_eq!(utf16_len("\u{1F600}"), 2);
        assert_eq!(slice_utf16_units("a\u{1F600}", 2), vec![0x61, 0xD83D]);
        assert_ne!(
            slice_utf16_units("a\u{1F600}", 2),
            slice_utf16_units("a\u{1F9ED}", 2)
        );
        assert_eq!(trim("\u{FEFF} a \u{2028}"), "a");
        assert_eq!(trim("\u{85}a"), "\u{85}a"); // NEL is not JavaScript whitespace
        assert_eq!(collapse_spaces(" a \n\t b "), " a b ");
    }

    #[test]
    fn cut_text_keeps_clusters_whole() {
        // Surrogate pair: backs up instead of producing U+FFFD.
        assert_eq!(cut_text("ab\u{1F600}cd", 3), "ab");
        assert_eq!(cut_text("ab\u{1F600}cd", 4), "ab\u{1F600}");
        // Combining vowel sign stays attached to its consonant.
        assert_eq!(cut_text("x की", 3), "x ");
        // Hindi dangling virama backs up to the previous whole syllable.
        assert_eq!(cut_text("रिकॉर्ड", 6), "रिकॉ");
        // NFD combining acute accent stays attached.
        assert_eq!(cut_text("cafe\u{0301}!", 4), "caf");
        // ZWJ/ZWNJ sequences do not leave a trailing joiner.
        assert_eq!(cut_text("x a\u{200D}b", 4), "x ");
        assert_eq!(cut_text("x a\u{200C}b", 4), "x ");
        assert_eq!(cut_text("a\u{200D}b", 2), "");
    }

    #[test]
    fn json_matches_stringify() {
        let v = Json::obj()
            .with("a", Json::Num(1.0))
            .with("b", Json::Str("q\"\\\n\u{1}\u{2028}".into()))
            .with("d", Json::Arr(vec![Json::Num(f64::NAN), Json::Num(0.5)]));
        assert_eq!(
            v.to_json_string(),
            "{\"a\":1,\"b\":\"q\\\"\\\\\\n\\u0001\u{2028}\",\"d\":[null,0.5]}"
        );
    }
}
