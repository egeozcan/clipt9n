//! Temporary: what a real RichEdit says about pictures and tables.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SMTO_NORMAL, WM_GETTEXT, WM_GETTEXTLENGTH, WM_PASTE, WM_SETTEXT,
};

use super::control_tests::{Host, RICH_EDIT};
use super::edit::{EditControl, EM_SELECTIONTYPE};
use super::edit_text::LineBreaks;
use super::{clipboard, focus, uia};
use crate::platform::RichClipboard;

const RTF: &[(&str, &str)] = &[
    ("dib", "{\\rtf1 Guten {\\pict\\dibitmap0\\picw1\\pich1\\picwgoal300\\pichgoal300 2800000001000000010000000100180000000000040000000000000000000000000000000000000000ff0000} Morgen}"),
    ("dib spaced", "{\\rtf1 Guten {\\pict\\picw1\\pich1\\picwgoal300\\pichgoal300\\dibitmap0 2800000001000000010000000100180000000000040000000000000000000000000000000000000000ff000000} Morgen}"),
    ("png", "{\\rtf1 Guten {\\pict\\pngblip\\picw1\\pich1\\picwgoal300\\pichgoal300 89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f0005000201af2a7ad50000000049454e44ae426082} Morgen}"),
    ("wmf", "{\\rtf1 Guten {\\pict\\wmetafile8\\picw1000\\pich1000\\picwgoal300\\pichgoal300 010009000003 0c000000 0000 03000000 0000 030000000000} Morgen}"),
    ("table", "{\\rtf1 a\\par\\trowd\\cellx1000\\cellx2000 x\\intbl\\cell y\\cell\\row\\pard b}"),
    ("link", "{\\rtf1 a {\\field{\\*\\fldinst HYPERLINK \"https://x.example\"}{\\fldrslt link}} b}"),
];

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Continue'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
[ComImport, Guid("00020D00-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IRichEditOle { [PreserveSig] int GetClientSite(out IntPtr site); [PreserveSig] int GetObjectCount(); }
public static class Ole {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr w, int m, IntPtr a, out IntPtr b);
  public static int Count(IntPtr w) {
    IntPtr p; SendMessageW(w, 0x400 + 60, IntPtr.Zero, out p);
    if (p == IntPtr.Zero) return -1;
    var o = (IRichEditOle)Marshal.GetObjectForIUnknown(p); Marshal.Release(p); return o.GetObjectCount();
  }
}
'@
[Console]::WriteLine("INFO msftedit " + (Get-Item C:\Windows\System32\msftedit.dll).VersionInfo.ProductVersion + " riched20 " + (Get-Item C:\Windows\System32\riched20.dll).VersionInfo.ProductVersion + " " + [Environment]::OSVersion + " " + [Environment]::Version)
$f = New-Object System.Windows.Forms.Form
$f.Text = 'clipt9n-diagnosis'; $f.Height = 700
$i = 0
$all = ($env:RTFS -split '\|\|') + 'pasted image'
foreach ($rtf in $all) {
  $r = New-Object System.Windows.Forms.RichTextBox
  $r.Top = 60 * $i; $r.Width = 300; $r.Height = 50
  $f.Controls.Add($r)
  $h = $r.Handle
  if ($rtf -eq 'pasted image') {
    [System.Windows.Forms.Clipboard]::SetImage((New-Object System.Drawing.Bitmap 10, 10))
    $r.Text = 'Guten  Morgen'; $r.Select(6, 0); $r.Paste()
  } else { $r.Rtf = $rtf }
  $r.SelectAll()
  $codes = ($r.Text.ToCharArray() | ForEach-Object { '{0:x}' -f [int]$_ }) -join ' '
  [Console]::WriteLine("INFO $i type=$($r.SelectionType) length=$($r.TextLength) objects=$([Ole]::Count($h)) text=$codes")
  [Console]::WriteLine("BOX $h")
  $i++
}
$f.Show()
[Console]::WriteLine('READY')
[System.Windows.Forms.Application]::Run($f)
"#;

fn send(window: isize, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    let mut answer = 0;
    // SAFETY: as in the other tests.
    unsafe {
        SendMessageTimeoutW(
            window as HWND,
            message,
            wparam,
            lparam,
            SMTO_NORMAL,
            30_000,
            &mut answer,
        );
    }
    answer as isize
}

fn describe(name: &str, window: isize) {
    const EM_SETSEL: u32 = 0x00b1;
    let class = focus::class_name(window);
    let units = send(window, WM_GETTEXTLENGTH, 0, 0);
    let mut text = vec![0u16; units as usize + 100];
    let len = send(window, WM_GETTEXT, text.len(), text.as_mut_ptr() as LPARAM);
    let text: Vec<String> = text[..len as usize]
        .iter()
        .map(|u| format!("{u:x}"))
        .collect();
    println!(
        "DIAG {name}: class {class} units {units} text {}",
        text.join(" ")
    );
    let control = EditControl::new(window, LineBreaks::OneUnit);
    use crate::platform::selection::TextControl;
    println!(
        "DIAG {name}: len {:?} in offsets {:?}",
        control.len(),
        control.selection()
    );
    for (start, end) in [(0, -1), (0, 5), (5, 8), (6, 7)] {
        send(window, EM_SETSEL, start, end as LPARAM);
        let kinds = send(window, EM_SELECTIONTYPE, 0, 0);
        let control = EditControl::new(window, LineBreaks::OneUnit);
        let read = control.read();
        let uia = uia::read_selection(uia::At::Window(window), Duration::from_secs(5));
        println!(
            "DIAG {name}: {start}..{end} kinds {kinds} objects {} read {read:?}",
            control.has_objects_selected()
        );
        println!("DIAG {name}: {start}..{end} uia {uia:?}");
    }
}

#[test]
fn diagnosis_of_pictures() {
    {
        let host = Host::start();
        let window = host.controls[RICH_EDIT];
        for (name, rtf) in RTF {
            let empty = [0u16];
            send(window, WM_SETTEXT, 0, empty.as_ptr() as LPARAM);
            let rich = RichClipboard(vec![("Rich Text Format".into(), rtf.as_bytes().to_vec())]);
            println!("DIAG put {}", clipboard::restore(&rich));
            send(window, WM_PASTE, 0, 0);
            describe(&format!("bare {name}"), window);
        }
    }
    let rtfs: Vec<&str> = RTF.iter().map(|(_, rtf)| *rtf).collect();
    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-STA", "-Command", SCRIPT])
        .env("RTFS", rtfs.join("||"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut boxes = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        println!("DIAG forms {line}");
        if let Some(handle) = line.strip_prefix("BOX ") {
            boxes.push(handle.trim().parse::<isize>().unwrap());
        }
        if line.starts_with("READY") {
            break;
        }
    }
    for (at, window) in boxes.iter().enumerate() {
        let name = RTF.get(at).map_or("pasted image", |(name, _)| *name);
        describe(&format!("forms {name}"), *window);
    }
    let _ = child.kill();
    let _ = child.wait();
}
