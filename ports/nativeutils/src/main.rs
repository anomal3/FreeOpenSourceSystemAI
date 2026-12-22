//! `coreutils` — the native FossAi shell utilities in one program.
//!
//! The program looks at the name it was started under (`/bin/ls` is a link to
//! `/bin/coreutils`), or, started as `coreutils`, at its first argument
//! (`coreutils ls -l`). The utilities themselves are uutils (coreutils,
//! findutils, diffutils, sed) and posixutils-rs (awk, grep, file); see NOTICE.

mod spawn;
mod sys;

use std::ffi::OsString;
use std::path::Path;

type Main = fn(std::vec::IntoIter<OsString>) -> i32;

macro_rules! uu {
    ($($name:literal => $krate:ident),* $(,)?) => {
        &[$(($name, (|args| $krate::uumain(args)) as Main)),*]
    };
}

/// uutils coreutils: name -> crate.
const UUTILS: &[(&str, Main)] = uu! {
    "[" => uu_test,
    "base32" => uu_base32,
    "base64" => uu_base64,
    "basename" => uu_basename,
    "basenc" => uu_basenc,
    "cat" => uu_cat,
    "chmod" => uu_chmod,
    "chown" => uu_chown,
    "cksum" => uu_cksum,
    "comm" => uu_comm,
    "cp" => uu_cp,
    "csplit" => uu_csplit,
    "cut" => uu_cut,
    "date" => uu_date,
    "dd" => uu_dd,
    "df" => uu_df,
    "dirname" => uu_dirname,
    "du" => uu_du,
    "echo" => uu_echo,
    "env" => uu_env,
    "expand" => uu_expand,
    "expr" => uu_expr,
    "factor" => uu_factor,
    "false" => uu_false,
    "fmt" => uu_fmt,
    "fold" => uu_fold,
    "head" => uu_head,
    "join" => uu_join,
    "link" => uu_link,
    "ln" => uu_ln,
    "ls" => uu_ls,
    "md5sum" => uu_md5sum,
    "mkdir" => uu_mkdir,
    "mktemp" => uu_mktemp,
    "mv" => uu_mv,
    "nl" => uu_nl,
    "nproc" => uu_nproc,
    "numfmt" => uu_numfmt,
    "od" => uu_od,
    "paste" => uu_paste,
    "printenv" => uu_printenv,
    "printf" => uu_printf,
    "pwd" => uu_pwd,
    "readlink" => uu_readlink,
    "realpath" => uu_realpath,
    "rm" => uu_rm,
    "rmdir" => uu_rmdir,
    "seq" => uu_seq,
    "sha1sum" => uu_sha1sum,
    "sha256sum" => uu_sha256sum,
    "sha512sum" => uu_sha512sum,
    "shuf" => uu_shuf,
    "sleep" => uu_sleep,
    "sort" => uu_sort,
    "split" => uu_split,
    "stat" => uu_stat,
    "sum" => uu_sum,
    "tac" => uu_tac,
    "tail" => uu_tail,
    "tee" => uu_tee,
    "test" => uu_test,
    "touch" => uu_touch,
    "tr" => uu_tr,
    "true" => uu_true,
    "truncate" => uu_truncate,
    "tsort" => uu_tsort,
    "uname" => uu_uname,
    "unexpand" => uu_unexpand,
    "uniq" => uu_uniq,
    "unlink" => uu_unlink,
    "wc" => uu_wc,
    "whoami" => uu_whoami,
    "yes" => uu_yes,
};

/// Utilities outside uutils coreutils: their entry points take `&[&str]` or
/// `ArgsOs`, not `uucore::Args`.
fn other(name: &str, args: Vec<OsString>) -> Option<i32> {
    let strings = || -> Result<Vec<String>, i32> {
        args.iter()
            .map(|a| {
                a.clone().into_string().map_err(|bad| {
                    eprintln!("{name}: invalid (non-UTF-8) argument: {}", bad.to_string_lossy());
                    1
                })
            })
            .collect()
    };
    Some(match name {
        "find" => match strings() {
            Ok(s) => {
                let s: Vec<&str> = s.iter().map(String::as_str).collect();
                let deps = findutils::find::StandardDependencies::new();
                findutils::find::find_main(&s, &deps)
            }
            Err(code) => code,
        },
        "xargs" => match strings() {
            Ok(s) => {
                let s: Vec<&str> = s.iter().map(String::as_str).collect();
                findutils::xargs::xargs_main(&s)
            }
            Err(code) => code,
        },
        "sed" => sed::sed::uumain(args.into_iter()),
        "diff" | "cmp" => {
            // diffutils reads its arguments from `std::env::args_os()`, the
            // program name first; in `coreutils diff …` form that is one too
            // many, which `binary_path` in diffutils would take as the name.
            let code = if name == "diff" {
                diffutilslib::diff::main(env_args())
            } else {
                diffutilslib::cmp::main(env_args())
            };
            exit_code(code)
        }
        // posixutils-rs read their arguments from the process themselves
        // (plib::process_args_os drops the coreutils in front).
        "awk" => {
            posix_awk::main();
            0
        }
        "grep" | "egrep" | "fgrep" => result_code(name, posix_grep::main()),
        "file" => result_code(name, posix_file::main()),
        _ => return None,
    })
}

fn result_code(name: &str, result: Result<(), Box<dyn std::error::Error>>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{name}: {err}");
            2
        }
    }
}
/// How many leading `argv` items to drop so that a reader of
/// `std::env::args_os()` sees `[utility, args…]`.
fn env_args() -> std::iter::Peekable<std::env::ArgsOs> {
    let mut args = std::env::args_os().peekable();
    if multicall_form() {
        args.next();
    }
    args
}

fn multicall_form() -> bool {
    let argv0 = std::env::args_os().next().unwrap_or_default();
    base_name(&argv0) == "coreutils"
}

fn exit_code(code: std::process::ExitCode) -> i32 {
    // ExitCode has no accessor; its Debug form is the number on unix.
    let text = format!("{code:?}");
    text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(1)
}

fn base_name(path: &OsString) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Every name this program answers to (for `coreutils --list` and the image
/// builder, which makes one link per name).
fn names() -> Vec<&'static str> {
    include_str!("../NAMES").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    let mut name = args.first().map(base_name).unwrap_or_default();
    if name == "coreutils" {
        match args.get(1).map(|a| a.to_string_lossy().into_owned()) {
            Some(list) if list == "--list" => {
                for n in names() {
                    println!("{n}");
                }
                return;
            }
            Some(util) if !util.starts_with('-') => {
                uucore::set_utility_is_second_arg();
                args.remove(0);
                // `coreutils ls` or a name stub: `coreutils /usr/lib/coreutils/bin/ls`.
                name = base_name(&OsString::from(util));
            }
            _ => {
                eprintln!("usage: coreutils <utility> [arguments...]   (coreutils --list: all utilities)");
                std::process::exit(1);
            }
        }
    }
    uucore::panic::mute_sigpipe_panic();
    sys::enter_start_dir();
    if let Some((_, main)) = UUTILS.iter().find(|(n, _)| *n == name) {
        std::process::exit(main(args.into_iter()));
    }
    if let Some(code) = other(&name, args) {
        std::process::exit(code);
    }
    eprintln!("coreutils: {name}: no such utility (coreutils --list)");
    std::process::exit(127);
}
