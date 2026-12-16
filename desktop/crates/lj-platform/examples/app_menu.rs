// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Installs the macOS menu bar in a window-less app, prints it, chooses each of the app's own
//! items and prints what arrives. `cargo run -p lj-platform --example app_menu`; add `stay` to
//! keep the app running and try the menu by hand.

#[cfg(target_os = "macos")]
fn main() {
    use dispatch2::{DispatchQueue, DispatchTime};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEventModifierFlags, NSMenu,
    };

    fn print(menu: &NSMenu, depth: usize) {
        for item in menu.itemArray().iter() {
            if item.isSeparatorItem() {
                println!("{}---", "  ".repeat(depth));
                continue;
            }
            let key = item.keyEquivalent().to_string();
            let mods = item.keyEquivalentModifierMask();
            let mut shortcut = String::new();
            if !key.is_empty() {
                for (flag, name) in [
                    (NSEventModifierFlags::Control, "ctrl+"),
                    (NSEventModifierFlags::Option, "opt+"),
                    (NSEventModifierFlags::Command, "cmd+"),
                ] {
                    if mods.contains(flag) {
                        shortcut.push_str(name);
                    }
                }
                shortcut.push_str(&match key.as_str() {
                    "\u{F703}" => "right".to_string(),
                    "\u{F702}" => "left".to_string(),
                    k => k.to_string(),
                });
            }
            println!("{}{} [{}]", "  ".repeat(depth), item.title(), shortcut);
            if let Some(sub) = item.submenu() {
                print(&sub, depth + 1);
            }
        }
    }

    let stay = std::env::args().any(|a| a == "stay");
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    lj_platform::install_app_menu(lj_platform::MenuTitles::default(), |command| {
        println!("command {command:?}")
    });
    // The menu is built on the main thread a moment after the call.
    let later = DispatchTime::try_from(std::time::Duration::from_millis(500)).expect("time");
    let _ = DispatchQueue::main().after(later, move || {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        let bar = app.mainMenu().expect("menu bar");
        print(&bar, 0);
        // The app's own items: File > first, Controls > all three.
        for (menu, index) in [(1, 0), (2, 0), (2, 1), (2, 2)] {
            let sub = bar
                .itemAtIndex(menu)
                .and_then(|i| i.submenu())
                .expect("submenu");
            sub.performActionForItemAtIndex(index);
        }
        if !stay {
            std::process::exit(0);
        }
    });
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("this example is for macOS");
}
