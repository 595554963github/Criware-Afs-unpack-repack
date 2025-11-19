extern crate afs_util;
extern crate getopts;

use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom};
use std::env;
use std::error::Error;
use std::fs::{File, DirBuilder};
use std::path::{Path, PathBuf};
use std::process;
use std::ffi::OsStr;

use afs_util::{AfsReader, AfsWriter};
use getopts::Options;

trait UnwrapOrBarfExt<T> {
    fn unwrap_or_barf(self, err_str: &str) -> T;
}

impl<T, E> UnwrapOrBarfExt<T> for Result<T, E>
where E: Error
{
    fn unwrap_or_barf(self, err_desc: &str) -> T {
        self.unwrap_or_else(|err| {
            let err_string = format!("{}: {}", err_desc, err);
            barf(&err_string);
        })
    }
}

impl<T> UnwrapOrBarfExt<T> for Option<T> {
    fn unwrap_or_barf(self, err_desc: &str) -> T {
        self.unwrap_or_else(|| {
            let err_string = format!("{}", err_desc);
            barf(&err_string);
        })
    }
}

struct SeekableBufReader<T: Read + Seek> {
    inner: BufReader<T>,
}

impl<T: Read + Seek> SeekableBufReader<T> {
    fn new(inner: T) -> Self {
        Self {
            inner: BufReader::new(inner),
        }
    }
}

impl<T: Read + Seek> Read for SeekableBufReader<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<T: Read + Seek> Seek for SeekableBufReader<T> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

struct RecursiveFileGetter {
    files: Vec<PathBuf>,
    idx: usize,
}

impl RecursiveFileGetter {
    fn new<P>(folder_path: P) -> io::Result<RecursiveFileGetter>
    where P: AsRef<Path>
    {
        let mut files = Vec::new();
        Self::collect_files_recursive(folder_path.as_ref(), &mut files)?;

        files.sort();

        Ok(RecursiveFileGetter {
            files,
            idx: 0,
        })
    }

    fn collect_files_recursive(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
        if dir.is_dir() {
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();

                if path.is_dir() {
                    Self::collect_files_recursive(&path, files)?;
                } else if path.is_file() {
                    files.push(path);
                }
            }
        }
        Ok(())
    }
}

impl Iterator for RecursiveFileGetter {
    type Item = Box<dyn ReadSeek>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.files.len() {
            None
        } else {
            let file_path = &self.files[self.idx];
            self.idx += 1;

            match File::open(file_path) {
                Ok(file) => {
                    // 使用 Box 来包装 trait 对象
                    Some(Box::new(SeekableBufReader::new(file)))
                },
                Err(_) => None,
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.files.len() - self.idx;
        (len, Some(len))
    }
}

impl ExactSizeIterator for RecursiveFileGetter {}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

fn main() {
    let args: Vec<String> = env::args().collect();
    let prog_name = args.get(0).unwrap_or(&"afs_util".to_string()).clone();

    // Create options
    let mut opts = Options::new();
    opts.optflag("e", "extract", "提取afs文件里的数据");
    opts.optflag("p", "pack", "将目录及子目录所有文件打包成afs文件");
    opts.optflag("h", "help", "打印此帮助菜单");

    let matches = opts.parse(&args[1..]).unwrap_or_barf("无法解析选项");

    if matches.opt_present("h") {
        help(&prog_name, opts);
    }

    let mut free_iter = matches.free.iter();

    if matches.opt_present("e") && matches.opt_present("p") {
        barf("不能同时使用提取和打包标志");
    }

    if !(matches.opt_present("e") || matches.opt_present("p")) {
        barf("必须指定打包或解压标志");
    }

    if matches.opt_present("e") {
        let afs_filename = free_iter.next().unwrap_or_barf("未指定AFS文件");
        extract(afs_filename);
        println!("已成功提取所有文件.");
    }

    if matches.opt_present("p") {
        let folder_name = free_iter.next().unwrap_or_barf("未指定文件夹名称");
        pack(folder_name);
        println!("所有文件已成功打包.");
    }
}

fn barf(message: &str) -> ! {
    println!("错误: {}", message);
    process::exit(1);
}

fn help(prog_name: &str, opts: Options) -> ! {
    let brief = format!("用法: {} (-e|-p) 输入", prog_name);
    println!("afs_util {}", env!("CARGO_PKG_VERSION"));
    print!("{}", opts.usage(&brief));
    process::exit(0);
}

fn extract(afs_filename: &str) {
    let afs_path = Path::new(afs_filename);

    let folder_name = afs_path.file_stem()
        .unwrap_or_barf("无效的afs文件名")
        .to_str()
        .unwrap_or_barf("无效的文件名编码");

    let file = BufReader::new(File::open(afs_filename).unwrap_or_barf("Afs文件未找到"));
    let mut afs = AfsReader::new(file).unwrap_or_barf("无法解析afs文件");

    DirBuilder::new()
        .recursive(true)
        .create(folder_name)
        .unwrap_or_barf("无法创建提取文件夹");

    let len = afs.len();
    for idx in 0..len {
        let mut entry = afs.open(idx).unwrap().unwrap_or_barf("无法从afs档案中提取文件");

        let output_path = Path::new(folder_name).join(format!("file_{:04}", idx));
        let mut out = BufWriter::new(File::create(output_path).unwrap_or_barf("无法创建输出文件"));

        io::copy(&mut entry, &mut out).unwrap_or_barf("无法从afs档案中提取文件");
    }
}

fn pack(folder_name: &str) {
    let afs_filename = format!("{}.afs", folder_name);

    println!("正在打包文件夹 '{}' 到 '{}'...", folder_name, afs_filename);
    println!("正在递归扫描文件...");

    let file_getter = RecursiveFileGetter::new(folder_name).unwrap_or_barf("无法读取文件夹内容");

    println!("找到 {} 个文件:", file_getter.files.len());
    for file in &file_getter.files {
        if let Ok(relative_path) = file.strip_prefix(folder_name) {
            println!("  {}", relative_path.display());
        } else {
            println!("  {}", file.display());
        }
    }

    let output_file = BufWriter::new(File::create(&afs_filename).unwrap_or_barf("无法创建afs文件"));

    let file_getter = RecursiveFileGetter::new(folder_name).unwrap_or_barf("无法读取文件夹内容");
    let afs_writer = AfsWriter::new(output_file, file_getter);
    afs_writer.write().unwrap_or_barf("写入afs文件时出错");
}
