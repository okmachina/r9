//! The shell's logic, apart from its system calls, so that it can be tested
//! on the host: splitting a command into words as rc's lexer does, and
//! finding the file to exec as rc's searchpath does, and where a `cd`
//! goes.  Neither touches the
//! heap, which never frees, since the shell reads commands until the end of
//! its input.  The shell's variables are here too, a table the parser
//! expands from: it is a cache of the process's environment, /env, which
//! the shell reloads before parsing each job and writes assignments
//! through to, as rc's variables live in its environment group.

#![cfg_attr(not(test), no_std)]

use core::ffi::CStr;

/// The most stages in a pipeline, as the shell's stage table.
pub const MAXSTAGES: usize = 16;

/// The most redirects in a command, as the shell's redirect table.
pub const MAXREDIR: usize = 8;

/// The most variables the shell holds.
pub const MAXVARS: usize = 16;

/// The longest a variable's name is, as rc's is short.
pub const MAXNAME: usize = 32;

/// The longest a variable's value is.
pub const MAXVALUE: usize = 256;

/// One stage of a pipeline, as parse leaves it: the byte offset in the
/// command buffer where the stage's words start, and how many words it
/// has.  The words of all stages sit at the start of the buffer, one after
/// another, as Words does; the stages partition them in order.  Both fit
/// in 16 bits, as the command buffer is 8 KiB: an offset is under 8192,
/// and a stage holds under 4096 words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    /// The byte offset in the command buffer where the stage's words start.
    pub offset: u16,
    /// How many words the stage has.
    pub count: u16,
}

/// A redirect, as parse leaves it: the descriptor it replaces (0 for `<`,
/// 1 for `>` and `>>`), the byte offset in the command buffer where its
/// filename's word starts, and whether it appends (`>>`) rather than
/// truncating (`>`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Redirect {
    /// The descriptor the redirect replaces.
    pub fd: u8,
    /// The byte offset in the command buffer of the filename's word.
    pub file: u16,
    /// Whether it appends (`>>`) rather than truncating (`>`).
    pub append: bool,
}

/// What parse makes of one job in a command line: its stages and
/// redirects, and the words packed into the buffer, one after another,
/// each NUL-terminated, as Words does.  `next` is where the next job in
/// the line starts, or the buffer's length if this was the last, and
/// `next_w` where its words go, so the shell can parse the next job after
/// running this one, with the variables this one set — as rc does, a
/// variable set by one job is visible to the next on the same line.
#[derive(Debug, PartialEq)]
pub struct ParseOut {
    /// The job's stages, in order.
    pub stages: [Stage; MAXSTAGES],
    /// How many stages there are.
    pub nstages: usize,
    /// The job's redirects, in order.
    pub redirects: [Redirect; MAXREDIR],
    /// How many redirects there are.
    pub nredirects: usize,
    /// Whether this job runs in the background (`&`).
    pub background: bool,
    /// Whether this is a job at all, or a blank line or a comment.
    pub is_job: bool,
    /// Where the next job in the line starts, or the buffer's length.
    pub next: usize,
    /// Where the next job's words go in the buffer.
    pub next_w: usize,
}

impl ParseOut {
    /// An empty parse, with no job.
    pub fn empty() -> Self {
        ParseOut {
            stages: [Stage { offset: 0, count: 0 }; MAXSTAGES],
            nstages: 0,
            redirects: [Redirect { fd: 0, file: 0, append: false }; MAXREDIR],
            nredirects: 0,
            background: false,
            is_job: false,
            next: 0,
            next_w: 0,
        }
    }

    /// This job's stages, in order.
    pub fn stages(&self) -> &[Stage] {
        &self.stages[..self.nstages]
    }

    /// This job's redirects, in order.
    pub fn redirects(&self) -> &[Redirect] {
        &self.redirects[..self.nredirects]
    }
}

/// What parse makes of one job in a command.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    /// The job.  No job is a blank line or a comment.
    Commands(ParseOut),
    /// The command goes on to the next line: a quote isn't closed, or the
    /// line ends with a backslash.
    More,
    /// The command uses rc syntax that isn't built.
    Unbuilt(u8),
    /// A pipeline with a stage that has no words, as rc reports it.
    EmptyStage,
    /// A pipeline with more stages than the shell's stage table holds.
    TooManyStages,
    /// A command with more redirects than the shell's redirect table holds.
    TooManyRedirects,
}

/// The bytes that aren't part of an unquoted word, as rc's wordchr, besides
/// the blanks, a newline, a comment's # and a quote: rc's syntax, which
/// isn't built.  `;`, `&`, `<` and `>` are built, so they aren't here, and
/// neither is `$` or `=`, which are built as expansion and assignment.
fn unbuilt(b: u8) -> bool {
    b"^`{}()".contains(&b)
}

/// Whether `cmd`, which ends with a newline, goes on to the next line, as
/// rc's lexer reads on: a quote that isn't closed, or a backslash before
/// the last newline, outside a quote or comment.
fn more(cmd: &[u8]) -> bool {
    let (mut quoting, mut comment) = (false, false);
    for (i, &b) in cmd.iter().enumerate() {
        match b {
            b'\n' => comment = false,
            _ if comment => {}
            b'\'' => quoting = !quoting,
            b'#' if !quoting => comment = true,
            b'\\' if !quoting && i + 2 == cmd.len() => return true,
            _ => {}
        }
    }
    quoting
}

/// A shell variable: a name and its value, as bytes.
#[derive(Debug, Clone, Copy)]
pub struct Var {
    name: [u8; MAXNAME],
    nlen: usize,
    value: [u8; MAXVALUE],
    vlen: usize,
}

/// The shell's variables, a cache of its environment in /env, as
/// rc's are the process's environment group: the shell reloads it
/// before parsing each job, so a variable a command set in /env is
/// visible to the next, and writes assignments through to /env, so
/// a command sees them there.  `status` is one of them, set by the
/// shell after each command, so `$status` is the last command's
/// status, as rc's is.  A value longer than MAXVALUE, or a name
/// longer than MAXNAME, stays in /env but not in the cache, so it
/// doesn't expand.
#[derive(Debug)]
pub struct Vars {
    vars: [Var; MAXVARS],
    nvars: usize,
}

impl Default for Vars {
    fn default() -> Self {
        Vars {
            vars: [Var { name: [0; MAXNAME], nlen: 0, value: [0; MAXVALUE], vlen: 0 }; MAXVARS],
            nvars: 0,
        }
    }
}

impl Vars {
    /// No variables.
    pub fn new() -> Self {
        Vars::default()
    }

    /// No variables again, as the shell clears the cache before
    /// reloading it from /env, so a variable removed there stops
    /// expanding.
    pub fn clear(&mut self) {
        self.nvars = 0;
    }

    /// The value of `name`, or none if it isn't set.
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        self.vars[..self.nvars]
            .iter()
            .find(|v| &v.name[..v.nlen] == name)
            .map(|v| &v.value[..v.vlen])
    }

    /// Set `name` to `value`, adding it if it isn't there.  False if the
    /// table is full, or the name or value is too long.
    pub fn set(&mut self, name: &[u8], value: &[u8]) -> bool {
        if name.len() > MAXNAME || value.len() > MAXVALUE {
            return false;
        }
        if let Some(v) = self.vars[..self.nvars].iter_mut().find(|v| &v.name[..v.nlen] == name) {
            v.value[..value.len()].copy_from_slice(value);
            v.vlen = value.len();
            return true;
        }
        if self.nvars >= MAXVARS {
            return false;
        }
        let v = &mut self.vars[self.nvars];
        v.name[..name.len()].copy_from_slice(name);
        v.nlen = name.len();
        v.value[..value.len()].copy_from_slice(value);
        v.vlen = value.len();
        self.nvars += 1;
        true
    }
}

/// Whether `b` starts a variable's name, as rc's is a letter or `_`.
fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

/// Whether `b` continues a variable's name, as rc's is a letter, a digit
/// or `_`.
fn name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether `word` is an assignment, `name=value`, as rc's is: a name, then
/// `=`, then the value.  The name is written into `name` and the value's
/// start returned, or none if it isn't one.
pub fn assignment(word: &[u8]) -> Option<(&[u8], usize)> {
    let eq = word.iter().position(|&b| b == b'=')?;
    let name = &word[..eq];
    if name.is_empty() || !name_start(name[0]) || !name.iter().all(|&b| name_char(b)) {
        return None;
    }
    Some((name, eq + 1))
}

/// Split one job of `input`, one or more lines each ending with a newline,
/// as rc's lexer does: words are separated by blanks; a single-quoted
/// section is part of the word it's in, blanks and newlines included, with
/// a doubled quote inside one standing for a quote; a # outside quotes
/// starts a comment, to the end of its line; and a backslash and newline
/// outside quotes are a blank.  Each word is written into `words`,
/// starting at `w_start`, followed by a NUL.  The words go in a buffer of
/// their own, not back into the input: a `$name` or `${name}` outside
/// quotes expands to the variable's value, as rc's does, or to nothing if
/// it isn't set, and a value longer than the `$name` it replaces would
/// overwrite the input's next byte, its newline included, if it went back
/// into the input.  A `$` with no name after it is literal.  A `|` outside
/// quotes and comments ends a stage and starts another, as rc's pipeline
/// does.  A `<` redirects the job's stdin from the file after it, a `>`
/// its stdout to it, truncating, and a `>>` its stdout to it, appending.
/// A `;` ends the job, as rc's sequence does, and a `&` does the same and
/// marks it as background; either way the parse stops there, and `next`
/// says where the next job starts in the input, and `next_w` where its
/// words go, so the shell runs this job before parsing the next, and a
/// variable it sets is visible to it.  A stage with no words, or more
/// stages than the table holds, is an error, as is a job with more
/// redirects than the table holds.
pub fn parse(input: &[u8], vars: &Vars, words: &mut [u8], start: usize, w_start: usize) -> Parsed {
    if more(&input[start..]) {
        return Parsed::More;
    }
    let mut out = ParseOut::empty();
    out.next_w = w_start;
    // Where the current stage's words start in the buffer: the next word
    // goes there, and a | moves it to where the next stage's first word
    // will go.
    let (mut r, mut w, mut n, mut start) = (start, w_start, 0, w_start);
    macro_rules! end_stage {
        () => {
            if n == 0 {
                return Parsed::EmptyStage;
            }
            if out.nstages >= MAXSTAGES {
                return Parsed::TooManyStages;
            }
            out.stages[out.nstages] = Stage { offset: start as u16, count: n as u16 };
            out.nstages += 1;
            n = 0;
            start = w;
        };
    }
    // End the job at a `;` or `&`, or the end of the line: record the
    // stage, and say where the next job starts and its words go.  A `;` or
    // `&` with no command before it is an empty job, as rc lets an empty
    // command stand, and the next job starts just past it.
    macro_rules! end_job {
        ($bg:expr, $next:expr) => {{
            if !(out.nstages == 0 && out.nredirects == 0 && n == 0) {
                if n == 0 {
                    return Parsed::EmptyStage;
                }
                if out.nstages >= MAXSTAGES {
                    return Parsed::TooManyStages;
                }
                out.stages[out.nstages] = Stage { offset: start as u16, count: n as u16 };
                out.nstages += 1;
                out.is_job = true;
            }
            out.background = $bg;
            out.next = $next;
            out.next_w = w;
            return Parsed::Commands(out);
        }};
    }
    loop {
        while r < input.len() && matches!(input[r], b' ' | b'\t') {
            r += 1;
        }
        match input.get(r) {
            None | Some(b'\n') => {
                end_job!(false, input.len());
            }
            Some(b'#') => {
                r += input[r..].iter().position(|&b| b == b'\n').unwrap_or(input.len() - r);
                continue;
            }
            Some(b'\\') if input.get(r + 1) == Some(&b'\n') => {
                r += 2;
                continue;
            }
            Some(b';') => {
                end_job!(false, r + 1);
            }
            Some(b'&') => {
                end_job!(true, r + 1);
            }
            Some(b'|') => {
                if n == 0 {
                    return Parsed::EmptyStage;
                }
                end_stage!();
                r += 1;
                continue;
            }
            Some(b'<') | Some(b'>') => {
                // A redirect: `< file`, `> file`, `>> file`.  The file is
                // the next word, read as a word and recorded as a redirect
                // rather than a command word.
                let (fd, append) = match input[r] {
                    b'<' => (0, false),
                    _ if input.get(r + 1) == Some(&b'>') => (1, true),
                    _ => (1, false),
                };
                r += if append { 2 } else { 1 };
                // Skip blanks to the filename.
                while r < input.len() && matches!(input[r], b' ' | b'\t') {
                    r += 1;
                }
                // Read the filename as a word, with quotes and expansion.
                let file_start = w;
                let mut file_n = 0;
                loop {
                    match input.get(r) {
                        Some(b'\'') => {
                            r += 1;
                            loop {
                                match (input[r], input.get(r + 1)) {
                                    (b'\'', Some(b'\'')) => r += 1,
                                    (b'\'', _) => break,
                                    _ => {}
                                }
                                words[w] = input[r];
                                (r, w) = (r + 1, w + 1);
                                file_n += 1;
                            }
                            r += 1;
                        }
                        Some(b' ' | b'\t' | b'\n' | b'#' | b'|' | b';' | b'&' | b'<' | b'>')
                        | None => break,
                        Some(b'\\') if input.get(r + 1) == Some(&b'\n') => break,
                        Some(&b) if unbuilt(b) => return Parsed::Unbuilt(b),
                        Some(&b) => {
                            // A `$name` in the filename expands too.
                            if b == b'$' {
                                r += 1;
                                let v = expand(input, &mut r, vars);
                                for &vb in v {
                                    words[w] = vb;
                                    w += 1;
                                    file_n += 1;
                                }
                                continue;
                            }
                            words[w] = b;
                            (r, w) = (r + 1, w + 1);
                            file_n += 1;
                        }
                    }
                }
                if file_n == 0 {
                    // No filename after the redirect: rc reports it.
                    return Parsed::Unbuilt(b'<');
                }
                words[w] = 0;
                w += 1;
                if out.nredirects >= MAXREDIR {
                    return Parsed::TooManyRedirects;
                }
                out.redirects[out.nredirects] = Redirect { fd, file: file_start as u16, append };
                out.nredirects += 1;
                continue;
            }
            _ => {}
        }
        loop {
            match input.get(r) {
                Some(b'\'') => {
                    r += 1;
                    loop {
                        match (input[r], input.get(r + 1)) {
                            (b'\'', Some(b'\'')) => r += 1,
                            (b'\'', _) => break,
                            _ => {}
                        }
                        words[w] = input[r];
                        (r, w) = (r + 1, w + 1);
                    }
                    r += 1;
                }
                Some(b' ' | b'\t' | b'\n' | b'#') | None => break,
                Some(b'|') | Some(b';') | Some(b'&') | Some(b'<') | Some(b'>') => break,
                Some(b'\\') if input.get(r + 1) == Some(&b'\n') => break,
                Some(&b) if unbuilt(b) => return Parsed::Unbuilt(b),
                Some(&b) => {
                    if b == b'$' {
                        // Expand `$name` or `${name}` into the word.
                        r += 1;
                        let v = expand(input, &mut r, vars);
                        for &vb in v {
                            words[w] = vb;
                            w += 1;
                        }
                        continue;
                    }
                    words[w] = b;
                    (r, w) = (r + 1, w + 1);
                }
            }
        }
        // What ended the word.  The words go in a buffer of their own, so
        // the NUL below never lands on what ended the word, as qtoken's
        // does when the word goes back into the input: it's still at r.
        let pipe = input.get(r) == Some(&b'|');
        let semi = input.get(r) == Some(&b';');
        let amp = input.get(r) == Some(&b'&');
        words[w] = 0;
        w += 1;
        n += 1;
        if pipe {
            // The word ended at a |: end the stage here, and read past it.
            end_stage!();
            r += 1;
        } else if semi {
            // The word ended at a ;: the next job starts past it.
            end_job!(false, r + 1);
        } else if amp {
            end_job!(true, r + 1);
        }
    }
}

/// Expand the `$` at `input[r]` (already read past), writing nothing itself:
/// return the value to copy into the word.  `$name` takes the longest name,
/// `${name}` takes it to the `}`, and a `$` with no name after it is a
/// literal `$`, returned as one byte.  An unset variable expands to
/// nothing, as rc's does.  The value is borrowed from `vars`, not `input`,
/// so the caller can copy it into the words while holding it.
fn expand<'a>(input: &[u8], r: &mut usize, vars: &'a Vars) -> &'a [u8] {
    match input.get(*r) {
        Some(b'{') => {
            *r += 1;
            let start = *r;
            while let Some(&b) = input.get(*r) {
                if b == b'}' {
                    break;
                }
                *r += 1;
            }
            let name = &input[start..*r];
            if input.get(*r) == Some(&b'}') {
                *r += 1;
            }
            vars.get(name).unwrap_or(b"")
        }
        Some(&b) if name_start(b) => {
            let start = *r;
            while let Some(&b) = input.get(*r) {
                if !name_char(b) {
                    break;
                }
                *r += 1;
            }
            vars.get(&input[start..*r]).unwrap_or(b"")
        }
        _ => b"$",
    }
}

/// The words parse left at the start of `cmd`.
pub fn words(cmd: &[u8], n: usize) -> impl Iterator<Item = &CStr> {
    let mut rest = cmd;
    (0..n).map(move |_| {
        let word = CStr::from_bytes_until_nul(rest).expect("parse ends each word with a NUL");
        rest = &rest[word.count_bytes() + 1..];
        word
    })
}

/// The file to exec for the command `word`, written into `buf`, as rc's
/// searchpath and Execute make it: a word starting with /, #, ./ or ../ is
/// used as it is, and any other is looked for in $path, which is /bin.
/// None if it won't fit, where Execute says "command name too long".
pub fn file<'a>(word: &[u8], buf: &'a mut [u8; 1024]) -> Option<&'a CStr> {
    let as_is = [&b"/"[..], b"#", b"./", b"../"].iter().any(|p| word.starts_with(p));
    let dir: &[u8] = if as_is { b"" } else { b"/bin/" };
    let n = dir.len() + word.len();
    if n >= buf.len() {
        return None;
    }
    buf[..dir.len()].copy_from_slice(dir);
    buf[dir.len()..n].copy_from_slice(word);
    buf[n] = 0;
    CStr::from_bytes_with_nul(&buf[..=n]).ok()
}

/// Where a `cd` with `args` goes: the one directory it names, or
/// no directory for no argument, which is the root — rc goes to
/// $home, and r9 has no home yet, so the root it starts at is the
/// one place a bare `cd` can mean.  More than one argument is
/// nothing at all, as rc's usage is.
pub fn cd_target<'a>(args: &[&'a CStr]) -> Option<Option<&'a CStr>> {
    match args {
        [] => Some(None),
        [dir] => Some(Some(dir)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The jobs of `cmd`, each its stages' words, as parse leaves them.
    fn jobs(cmd: &str) -> Result<Vec<JobOut>, Parsed> {
        jobs_vars(cmd, &Vars::new())
    }

    /// A job's stages and redirects, as parse leaves them.
    #[derive(Debug, PartialEq)]
    struct JobOut {
        stages: Vec<Vec<String>>,
        redirects: Vec<(u8, String, bool)>,
        background: bool,
    }

    fn jobs_vars(cmd: &str, vars: &Vars) -> Result<Vec<JobOut>, Parsed> {
        let input = cmd.as_bytes();
        // Room for the words, which an expansion can make longer than the
        // input they came from.
        let mut words_buf = [0u8; 4096];
        let mut out = Vec::new();
        let (mut pos, mut wpos) = (0, 0);
        loop {
            match parse(input, vars, &mut words_buf, pos, wpos) {
                Parsed::Commands(p) => {
                    if p.is_job {
                        out.push(JobOut {
                            stages: p
                                .stages()
                                .iter()
                                .map(|s| {
                                    words(&words_buf[s.offset as usize..], s.count as usize)
                                        .map(|w| w.to_str().unwrap().to_string())
                                        .collect()
                                })
                                .collect(),
                            redirects: p
                                .redirects()
                                .iter()
                                .map(|r| {
                                    let f =
                                        CStr::from_bytes_until_nul(&words_buf[r.file as usize..])
                                            .unwrap()
                                            .to_str()
                                            .unwrap()
                                            .to_string();
                                    (r.fd, f, r.append)
                                })
                                .collect(),
                            background: p.background,
                        });
                    }
                    pos = p.next;
                    wpos = p.next_w;
                    if pos >= input.len() {
                        return Ok(out);
                    }
                }
                other => return Err(other),
            }
        }
    }

    #[test]
    fn words_split_on_blanks() {
        assert_eq!(
            jobs("factor 21\n").unwrap(),
            [JobOut { stages: vec![vec!["factor".to_string(), "21".to_string()]], redirects: vec![], background: false }]
        );
        assert_eq!(
            jobs("  echo \t a  b \n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a".to_string(), "b".to_string()]],
            "runs of blanks"
        );
        assert_eq!(jobs("\n").unwrap(), Vec::<JobOut>::new(), "a blank line");
        assert_eq!(jobs(" \t\n").unwrap(), Vec::<JobOut>::new(), "only blanks");
        assert_eq!(jobs("cat #c/cons\n").unwrap()[0].stages, vec![vec!["cat".to_string()]], "# starts a comment");
        assert_eq!(jobs("echo a#b\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a".to_string()]], "anywhere outside quotes");
        assert_eq!(jobs("# all comment\n").unwrap(), Vec::<JobOut>::new());
        assert_eq!(jobs("echo a\\b\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a\\b".to_string()]], "a backslash in a word");
    }

    #[test]
    fn quotes_are_rcs() {
        assert_eq!(jobs("echo 'a b'\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a b".to_string()]]);
        assert_eq!(jobs("cat '#c/cons'\n").unwrap()[0].stages, vec![vec!["cat".to_string(), "#c/cons".to_string()]], "a quoted #");
        assert_eq!(jobs("echo 'it''s'\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "it's".to_string()]], "a doubled quote");
        assert_eq!(jobs("echo x'y z'w\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "xy zw".to_string()]], "joined to the word");
        assert_eq!(jobs("echo ''\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "".to_string()]], "an empty word");
        assert_eq!(jobs("echo ';'\n").unwrap()[0].stages, vec![vec!["echo".to_string(), ";".to_string()]], "quoted syntax");
    }

    #[test]
    fn a_command_goes_on() {
        assert_eq!(jobs("echo 'a\n"), Err(Parsed::More), "an open quote");
        assert_eq!(jobs("echo 'a\nb'\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a\nb".to_string()]], "a newline in quotes");
        assert_eq!(jobs("echo a\\\n"), Err(Parsed::More), "a backslash at the end");
        assert_eq!(jobs("echo a\\\nb\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a".to_string(), "b".to_string()]], "a blank");
        assert_eq!(jobs("echo a #'\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a".to_string()]], "a quote in a comment");
        assert_eq!(jobs("echo a #x\\\n").unwrap()[0].stages, vec![vec!["echo".to_string(), "a".to_string()]], "a comment doesn't go on");
    }

    #[test]
    fn unbuilt_syntax() {
        for c in ["^", "`", "{", "}", "(", ")"] {
            let cmd = format!("echo a{c}b\n");
            assert_eq!(jobs(&cmd), Err(Parsed::Unbuilt(c.as_bytes()[0])), "{c}");
        }
    }

    #[test]
    fn pipelines_split_into_stages() {
        assert_eq!(
            jobs("echo hello | cat\n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "hello".to_string()], vec!["cat".to_string()]]
        );
        assert_eq!(
            jobs("echo a|cat\n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a".to_string()], vec!["cat".to_string()]],
            "no blanks around the |"
        );
        assert_eq!(
            jobs("echo a | cat | wc\n").unwrap()[0].stages,
            vec![
                vec!["echo".to_string(), "a".to_string()],
                vec!["cat".to_string()],
                vec!["wc".to_string()]
            ],
            "three stages"
        );
        assert_eq!(
            jobs("  echo a  |  cat  \n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a".to_string()], vec!["cat".to_string()]],
            "runs of blanks"
        );
        assert_eq!(
            jobs("echo 'a | b' | cat\n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a | b".to_string()], vec!["cat".to_string()]],
            "a | in quotes is literal"
        );
        assert_eq!(
            jobs("echo a | cat # | wc\n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a".to_string()], vec!["cat".to_string()]],
            "a | in a comment is literal"
        );
    }

    #[test]
    fn pipelines_with_an_empty_stage() {
        assert_eq!(jobs("echo a |\n"), Err(Parsed::EmptyStage), "after the |");
        assert_eq!(jobs("| cat\n"), Err(Parsed::EmptyStage), "before the |");
        assert_eq!(jobs("echo a || cat\n"), Err(Parsed::EmptyStage), "between two |");
        assert_eq!(jobs("|\n"), Err(Parsed::EmptyStage), "only a |");
    }

    #[test]
    fn sequences_split_into_jobs() {
        assert_eq!(
            jobs("echo a ; echo b\n").unwrap(),
            [
                JobOut { stages: vec![vec!["echo".to_string(), "a".to_string()]], redirects: vec![], background: false },
                JobOut { stages: vec![vec!["echo".to_string(), "b".to_string()]], redirects: vec![], background: false },
            ]
        );
        assert_eq!(
            jobs("echo a;echo b\n").unwrap().len(),
            2,
            "no blanks around the ;"
        );
        assert_eq!(
            jobs("echo a | cat ; echo b\n").unwrap()[0].stages,
            vec![vec!["echo".to_string(), "a".to_string()], vec!["cat".to_string()]],
            "a pipeline, then a sequence"
        );
        assert_eq!(
            jobs("echo a ;\n").unwrap().len(),
            1,
            "a trailing ;"
        );
        assert_eq!(jobs(";\n").unwrap(), Vec::<JobOut>::new(), "only a ;");
        assert_eq!(jobs("echo ';' ; echo b\n").unwrap().len(), 2, "a ; in quotes is literal");
    }

    #[test]
    fn background_marks_the_job() {
        assert_eq!(
            jobs("echo a & echo b\n").unwrap(),
            [
                JobOut { stages: vec![vec!["echo".to_string(), "a".to_string()]], redirects: vec![], background: true },
                JobOut { stages: vec![vec!["echo".to_string(), "b".to_string()]], redirects: vec![], background: false },
            ]
        );
        assert_eq!(jobs("echo a&\n").unwrap()[0].background, true, "no blanks around the &");
        assert_eq!(jobs("echo a & \n").unwrap()[0].background, true, "a trailing &");
    }

    #[test]
    fn redirects_are_recorded() {
        assert_eq!(
            jobs("cat < /dev/time\n").unwrap()[0].redirects,
            vec![(0, "/dev/time".to_string(), false)]
        );
        assert_eq!(
            jobs("echo hi > /dev/cons\n").unwrap()[0].redirects,
            vec![(1, "/dev/cons".to_string(), false)]
        );
        assert_eq!(
            jobs("echo hi >> /dev/cons\n").unwrap()[0].redirects,
            vec![(1, "/dev/cons".to_string(), true)]
        );
        assert_eq!(
            jobs("cat < in > out\n").unwrap()[0].redirects,
            vec![(0, "in".to_string(), false), (1, "out".to_string(), false)]
        );
        assert_eq!(
            jobs("echo a|cat > out\n").unwrap()[0].redirects,
            vec![(1, "out".to_string(), false)],
            "a redirect after a pipeline"
        );
        assert_eq!(jobs("echo hi >\n"), Err(Parsed::Unbuilt(b'<')), "no filename");
    }

    #[test]
    fn variables_expand() {
        let mut vars = Vars::new();
        assert!(vars.set(b"greet", b"hello"));
        assert_eq!(
            jobs_vars("echo $greet\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "hello".to_string()]]
        );
        assert_eq!(
            jobs_vars("echo ${greet}!\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "hello!".to_string()]],
            "braces delimit the name"
        );
        assert_eq!(
            jobs_vars("echo a$greet b\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "ahello".to_string(), "b".to_string()]],
            "joined to the word"
        );
        assert_eq!(
            jobs_vars("echo $unset\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "".to_string()]],
            "an unset variable is empty"
        );
        assert_eq!(
            jobs_vars("echo $$\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "$$".to_string()]],
            "a $ with no name is literal; $$ is the pid, which isn't built yet"
        );
        assert_eq!(
            jobs_vars("echo '$greet'\n", &vars).unwrap()[0].stages,
            vec![vec!["echo".to_string(), "$greet".to_string()]],
            "a $ in quotes is literal"
        );
    }

    #[test]
    fn a_variable_set_by_one_job_is_visible_to_the_next() {
        // Parse one job at a time, as the shell does: run the first, set
        // its variable, then parse the next, so `$x` sees the `x` the
        // first job set, as rc's does for `x=hello; echo $x`.
        let input = b"x=hello; echo $x\n";
        let mut words_buf = [0u8; 64];
        let mut vars = Vars::new();
        let (mut pos, mut wpos) = (0, 0);
        let mut seen = Vec::new();
        loop {
            match parse(input, &vars, &mut words_buf, pos, wpos) {
                Parsed::Commands(p) => {
                    if p.is_job {
                        let words: Vec<String> = p
                            .stages()
                            .iter()
                            .flat_map(|s| {
                                words(&words_buf[s.offset as usize..], s.count as usize)
                                    .map(|w| w.to_str().unwrap().to_string())
                            })
                            .collect();
                        // An assignment-only job sets the variable.
                        if words.len() == 1 {
                            if let Some((name, v)) = assignment(words[0].as_bytes()) {
                                vars.set(name, &words[0].as_bytes()[v..]);
                            }
                        }
                        seen.push(words);
                    }
                    pos = p.next;
                    wpos = p.next_w;
                    if pos >= input.len() {
                        break;
                    }
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(
            seen,
            vec![vec!["x=hello".to_string()], vec!["echo".to_string(), "hello".to_string()],],
            "the second job expands $x to what the first set"
        );
    }

    #[test]
    fn assignments_are_words() {
        // `name=value` is a word; the shell (main.rs) treats a command of
        // only assignments as an assignment, and sets the variable.
        assert_eq!(
            jobs("x=hello\n").unwrap()[0].stages,
            vec![vec!["x=hello".to_string()]]
        );
        assert_eq!(assignment(b"x=hello"), Some((b"x".as_slice(), 2)));
        assert_eq!(assignment(b"x="), Some((b"x".as_slice(), 2)), "an empty value");
        assert_eq!(assignment(b"1x=a"), None, "a name can't start with a digit");
        assert_eq!(assignment(b"x-y=a"), None, "a name has no -");
        assert_eq!(assignment(b"echo"), None, "no =");
        assert_eq!(assignment(b"=x"), None, "no name");
    }

    #[test]
    fn files_are_searched_for_as_rcs() {
        let mut buf = [0; 1024];
        let mut f = |w: &str| file(w.as_bytes(), &mut buf).map(|f| f.to_str().unwrap().to_string());
        assert_eq!(f("factor").as_deref(), Some("/bin/factor"), "in $path");
        assert_eq!(f("/bin/echo").as_deref(), Some("/bin/echo"), "from the root");
        assert_eq!(f("#//boot/echo").as_deref(), Some("#//boot/echo"), "a device's");
        assert_eq!(f("./x").as_deref(), Some("./x"));
        assert_eq!(f("../x").as_deref(), Some("../x"));
        assert_eq!(f(".x").as_deref(), Some("/bin/.x"), "not ./");
        assert_eq!(f(&"x".repeat(1018)).map(|s| s.len()), Some(1023), "the longest that fits");
        assert_eq!(f(&"x".repeat(1019)), None, "too long");
    }

    #[test]
    fn cd_goes_where_it_is_told() {
        assert_eq!(cd_target(&[]), Some(None), "no argument is the root");
        assert_eq!(cd_target(&[c"/bin"]), Some(Some(c"/bin")), "one directory");
        assert_eq!(cd_target(&[c".."]), Some(Some(c"..")), "a relative one");
        assert_eq!(cd_target(&[c"/bin", c"/dev"]), None, "two is usage");
    }
}
