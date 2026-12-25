//! Everything a menu or a shortcut can do.
//!
//! An action that nothing handles yet is off in the menus.

use crate::{State, overlay::Item};
use gpui_kit::component::input;
use gpui_kit::*;
use selisik_core::keybindings::Os;

/// Where new versions are.
pub(crate) const RELEASES: &str = "https://github.com/naufalzhafran/selisik-app/releases/latest";

gpui_kit::actions!(
    selisik,
    [
        About,
        Accept,
        AddOwnDatabase,
        AddRow,
        Appearance,
        Cancel,
        CloneRows,
        CloseTab,
        CommitTransaction,
        ConfirmUnsavedTabs,
        ContactSupport,
        CreateBackup,
        DecreaseEditorFontSize,
        DeleteRows,
        Disconnect,
        EditBackspace,
        EditNext,
        EditPrevious,
        ExportData,
        FirstPage,
        FocusFilter,
        ForceCloseTab,
        FormatQuery,
        HideApp,
        HideOthers,
        ImportConnections,
        ImportQueries,
        IncreaseEditorFontSize,
        KeyboardShortcuts,
        LastPage,
        Minimize,
        NewTab,
        NewWindow,
        NextPage,
        NextResult,
        NextTab,
        OpenDiagram,
        OpenInSqlEditor,
        OpenValueEditor,
        PasteAsNewRows,
        PreviousPage,
        PreviousResult,
        PreviousTab,
        PrivacyMode,
        UpdatePin,
        QuickSearch,
        QuickSearchAltOpen,
        QuickSearchAltOpenInBackground,
        QuickSearchOpen,
        QuickSearchOpenInBackground,
        Quit,
        Reconnect,
        Refresh,
        ReopenTab,
        ResetEditorFontSize,
        Restart,
        RestoreBackup,
        RollbackTransaction,
        RunPrimary,
        RunPrimaryToFile,
        RunSecondary,
        RunSecondaryToFile,
        Save,
        SearchResults,
        SelectDown,
        SelectEditor,
        SelectUp,
        SetNull,
        ShowAll,
        ShowUserConfig,
        SwitchPane,
        SwitchTab1,
        SwitchTab2,
        SwitchTab3,
        SwitchTab4,
        SwitchTab5,
        SwitchTab6,
        SwitchTab7,
        SwitchTab8,
        SwitchTab9,
        ToggleComment,
        ToggleFullScreen,
        TogglePrimarySidebar,
        ToggleSecondarySidebar,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ZoomWindow,
    ]
);

const MAC: bool = cfg!(target_os = "macos");

/// A menu entry, for the system's menu bar and the app's own menu.
pub(crate) enum Entry {
    Separator,
    Action(&'static str, Box<dyn Action>),
    Checked(&'static str, Box<dyn Action>, bool),
    /// What the system does itself, such as copying.
    System(&'static str, Box<dyn Action>, OsAction),
    Services,
}

fn entry(name: &'static str, action: impl Action) -> Entry {
    Entry::Action(name, Box::new(action))
}

/// The menus, in order.
pub(crate) fn menus(cx: &App) -> Vec<(&'static str, Vec<Entry>)> {
    use Entry::{Checked, Separator, Services, System};
    let settings = State::get(cx).settings();
    let mut menus = Vec::new();
    if MAC {
        menus.push((
            "Selisik",
            vec![
                entry("About Selisik", About),
                Services,
                entry("Hide", HideApp),
                entry("Hide Others", HideOthers),
                entry("Show All", ShowAll),
                entry("Quit", Quit),
            ],
        ));
    }
    let mut file = vec![
        entry("New Window", NewWindow),
        entry("New Tab", NewTab),
        entry("Close Tab", CloseTab),
        Separator,
        entry("Import Saved Queries", ImportQueries),
        entry("Import Saved Connections", ImportConnections),
        entry("Quick Search", QuickSearch),
        entry("Reconnect", Reconnect),
        entry("Disconnect", Disconnect),
    ];
    if !MAC {
        file.push(entry("Exit", Quit));
    }
    let edit = vec![
        System("Undo", Box::new(input::Undo), OsAction::Undo),
        System("Redo", Box::new(input::Redo), OsAction::Redo),
        Separator,
        System("Cut", Box::new(input::Cut), OsAction::Cut),
        System("Copy", Box::new(input::Copy), OsAction::Copy),
        System("Paste", Box::new(input::Paste), OsAction::Paste),
        entry("Paste as new rows", PasteAsNewRows),
        System(
            "Select All",
            Box::new(input::SelectAll),
            OsAction::SelectAll,
        ),
    ];
    let view = vec![
        entry("Reset Zoom", ZoomReset),
        entry("Zoom In", ZoomIn),
        entry("Zoom Out", ZoomOut),
        Separator,
        entry("Reset Editor Font Size", ResetEditorFontSize),
        entry("Increase Editor Font Size", IncreaseEditorFontSize),
        entry("Decrease Editor Font Size", DecreaseEditorFontSize),
        Separator,
        entry("Toggle Primary Sidebar", TogglePrimarySidebar),
        entry("Toggle Secondary Sidebar", ToggleSecondarySidebar),
        Separator,
        entry("Appearance", Appearance),
        entry("Toggle Full Screen", ToggleFullScreen),
        Checked(
            "Toggle Privacy Mode",
            Box::new(PrivacyMode),
            settings.privacy_mode,
        ),
        Checked(
            "Confirm Before Closing Unsaved Tabs",
            Box::new(ConfirmUnsavedTabs),
            !settings.dont_confirm_window_close,
        ),
    ];
    let mut tools = vec![
        entry("Create a Database Backup", CreateBackup),
        entry("Restore a Database Backup", RestoreBackup),
        Separator,
        entry("Export Data", ExportData),
        Separator,
        entry("Open ER Diagram", OpenDiagram),
    ];
    if crate::lock::is_locked(cx) {
        tools.extend([Separator, entry("Update Pin", UpdatePin)]);
    }
    menus.extend([
        ("File", file),
        ("Edit", edit),
        ("View", view),
        ("Tools", tools),
    ]);
    if MAC {
        menus.push((
            "Window",
            vec![entry("Minimize", Minimize), entry("Zoom", ZoomWindow)],
        ));
    }
    let mut help = vec![
        entry("Keyboard Shortcuts", KeyboardShortcuts),
        entry("Contact Support", ContactSupport),
        Separator,
        entry("Add Selisik's Database", AddOwnDatabase),
        entry("Show User Config in Filesystem", ShowUserConfig),
        entry("Restart Selisik", Restart),
    ];
    if !MAC {
        help.extend([Separator, entry("About Selisik", About)]);
    }
    menus.push(("Help", help));
    menus
}

/// Shows the menus in the system's menu bar. Call again after a change.
pub(crate) fn update_menu_bar(cx: &mut App) {
    let menus = menus(cx).into_iter().map(|(name, entries)| {
        let items = entries.into_iter().map(|entry| match entry {
            Entry::Separator => MenuItem::separator(),
            Entry::Services => MenuItem::os_submenu("Services", SystemMenuType::Services),
            Entry::Action(name, action) => native_item(name, action, None, false),
            Entry::Checked(name, action, checked) => native_item(name, action, None, checked),
            Entry::System(name, action, os) => native_item(name, action, Some(os), false),
        });
        Menu::new(name).items(items)
    });
    let menus: Vec<_> = menus.collect();
    cx.set_menus(menus);
}

fn native_item(
    name: &'static str,
    action: Box<dyn Action>,
    os_action: Option<OsAction>,
    checked: bool,
) -> MenuItem {
    MenuItem::Action {
        name: name.into(),
        action,
        os_action,
        checked,
        disabled: false,
    }
}

/// The same menus for the app's own menu button, where there is no menu bar.
pub(crate) fn menu_items(window: &Window, cx: &App) -> Vec<Item> {
    let item = |name: &'static str, action: Box<dyn Action>| {
        let shortcut = window
            .highest_precedence_binding_for_action(action.as_ref())
            .and_then(|binding| {
                let key = binding.keystrokes().first()?;
                Some(key.display(cx.platform_info().os).to_string())
            });
        let enabled = window.is_action_available(action.as_ref(), cx);
        Item::new(name, move |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        })
        .shortcut(shortcut)
        .disabled(!enabled)
    };
    let menus = menus(cx).into_iter().map(|(name, entries)| {
        let entries = entries.into_iter().filter_map(|entry| {
            Some(match entry {
                Entry::Separator => Item::separator(),
                Entry::Services => return None,
                Entry::Action(name, action) | Entry::System(name, action, _) => item(name, action),
                Entry::Checked(name, action, checked) => item(name, action).checked(checked),
            })
        });
        Item::submenu(name, entries.collect())
    });
    menus.collect()
}

fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &App) -> Option<KeyBinding> {
    let context = context.map(|text| {
        KeyBindingContextPredicate::parse(text)
            .expect("written in this file")
            .into()
    });
    // A shortcut from the configuration can name a key that does not exist.
    KeyBinding::load(keys, Box::new(action), context, false, None, cx)
        .inspect_err(|error| tracing::warn!("Shortcut {keys}: {error}"))
        .ok()
}

/// Binds the shortcuts, which users can change in their configuration.
pub(crate) fn init(cx: &mut App) {
    const WINDOW: &str = "Workspace";
    const DIALOG: &str = "SelisikDialog";
    const SEARCH: &str = "QuickSearch";
    // More than one line, so these keys do not leave the text.
    const TEXT: &str = "ValueEditor > Input";
    const GRID: &str = "Grid";
    // The tab with a query editor and its results.
    const QUERY: &str = "QueryTab";
    const EDITOR: &str = "SqlEditor > Input";
    const CELL: &str = "GridEditor > Input";
    let mut keys = Vec::new();
    macro_rules! configured {
        ($($name:literal => $action:expr, in $context:expr),* $(,)?) => {$(
            for shortcut in State::get(cx).config.shortcuts($name, Os::CURRENT) {
                keys.extend(bind(&shortcut.to_gpui(), $action, Some($context), cx));
            }
        )*};
        ($($name:literal => $action:ident in $context:expr),* $(,)?) => {
            // Before the shortcuts of a focused input.
            configured! {$(
                $name => $action, in $context,
                $name => $action, in &format!("{} > Input", $context),
            )*}
        };
    }
    configured! {
        "general.refresh" => Refresh in WINDOW,
        "general.addRow" => AddRow in WINDOW,
        "general.save" => Save in WINDOW,
        "general.openInSqlEditor" => OpenInSqlEditor in WINDOW,
        "tableTable.nextPage" => NextPage in WINDOW,
        "tableTable.previousPage" => PreviousPage in WINDOW,
        "tableTable.firstPage" => FirstPage in WINDOW,
        "tableTable.lastPage" => LastPage in WINDOW,
        "tableTable.focusOnFilterInput" => FocusFilter in WINDOW,
        "general.openQuickSearch" => QuickSearch in WINDOW,
        "tab.closeTab" => CloseTab in WINDOW,
        "tab.forceCloseTab" => ForceCloseTab in WINDOW,
        "tab.nextTab" => NextTab in WINDOW,
        "tab.previousTab" => PreviousTab in WINDOW,
        "tab.reopenLastClosedTab" => ReopenTab in WINDOW,
        "tab.switchTab1" => SwitchTab1 in WINDOW,
        "tab.switchTab2" => SwitchTab2 in WINDOW,
        "tab.switchTab3" => SwitchTab3 in WINDOW,
        "tab.switchTab4" => SwitchTab4 in WINDOW,
        "tab.switchTab5" => SwitchTab5 in WINDOW,
        "tab.switchTab6" => SwitchTab6 in WINDOW,
        "tab.switchTab7" => SwitchTab7 in WINDOW,
        "tab.switchTab8" => SwitchTab8 in WINDOW,
        "tab.switchTab9" => SwitchTab9 in WINDOW,
        "quickSearch.focusSearch" => QuickSearch in WINDOW,
        "quickSearch.close" => Cancel in SEARCH,
        "quickSearch.selectUp" => SelectUp in SEARCH,
        "quickSearch.selectDown" => SelectDown in SEARCH,
        "quickSearch.open" => QuickSearchOpen in SEARCH,
        "quickSearch.altOpen" => QuickSearchAltOpen in SEARCH,
        "quickSearch.openInBackground" => QuickSearchOpenInBackground in SEARCH,
        "quickSearch.altOpenInBackground" => QuickSearchAltOpenInBackground in SEARCH,
    }
    configured! {
        "queryEditor.selectEditor" => SelectEditor in QUERY,
        "queryEditor.primaryQueryAction" => RunPrimary in QUERY,
        "queryEditor.secondaryQueryAction" => RunSecondary in QUERY,
        "queryEditor.primaryQueryToFileAction" => RunPrimaryToFile in QUERY,
        "queryEditor.secondaryQueryToFileAction" => RunSecondaryToFile in QUERY,
        "queryEditor.selectNextResult" => NextResult in QUERY,
        "queryEditor.selectPreviousResult" => PreviousResult in QUERY,
        "queryEditor.switchPaneFocus" => SwitchPane in QUERY,
        "queryEditor.manualCommit" => CommitTransaction in QUERY,
        "queryEditor.manualRollback" => RollbackTransaction in QUERY,
    }
    configured! {
        "queryEditor.openTableFilter" => SearchResults, in "QueryTab > Grid",
    }
    // In a cell that is being edited, the input has its own.
    configured! {
        "general.copySelection" => input::Copy, in GRID,
        "general.pasteSelection" => input::Paste, in GRID,
        "general.cloneSelection" => CloneRows, in GRID,
        "general.deleteSelection" => DeleteRows, in GRID,
        "general.undo" => input::Undo, in GRID,
        "general.redo" => input::Redo, in GRID,
        "tableTable.openEditorModal" => OpenValueEditor, in GRID,
        "tableTable.pasteAsNewRows" => PasteAsNewRows, in GRID,
        "tableTable.nullSelection" => SetNull, in GRID,
    }
    // `secondary` is Command on macOS and Control elsewhere.
    macro_rules! fixed {
        ($($key:expr => $action:expr, $context:expr);* $(;)?) => {
            $(keys.extend(bind($key, $action, $context, cx));)*
        };
    }
    fixed! {
        "secondary-shift-n" => NewWindow, None;
        "secondary-t" => NewTab, Some(WINDOW);
        "secondary-i" => ImportQueries, Some(WINDOW);
        "shift-secondary-q" => Disconnect, Some(WINDOW);
        "secondary-0" => ZoomReset, None;
        "secondary-=" => ZoomIn, None;
        "secondary-+" => ZoomIn, None;
        "secondary--" => ZoomOut, None;
        "secondary-shift-." => IncreaseEditorFontSize, Some(WINDOW);
        "secondary-shift-," => DecreaseEditorFontSize, Some(WINDOW);
        if MAC { "cmd-b" } else { "alt-s" } => TogglePrimarySidebar, Some(WINDOW);
        if MAC { "ctrl-cmd-f" } else { "f11" } => ToggleFullScreen, Some(WINDOW);
        "escape" => Cancel, Some(WINDOW);
        "escape" => Cancel, Some("Workspace > Input");
        "escape" => Cancel, Some(DIALOG);
        "enter" => Accept, Some(DIALOG);
        "enter" => Accept, Some("SelisikDialog > Input");
        "up" => SelectUp, Some("SelisikDialog > Input");
        "down" => SelectDown, Some("SelisikDialog > Input");
        "enter" => input::Enter { secondary: false, shift: false }, Some(TEXT);
        "up" => input::MoveUp, Some(TEXT);
        "down" => input::MoveDown, Some(TEXT);
        "secondary-shift-f" => FormatQuery, Some(EDITOR);
        "secondary-/" => ToggleComment, Some(EDITOR);
        "ctrl-space" => input::ShowCompletions, Some(EDITOR);
        "ctrl-escape" => Cancel, Some(EDITOR);
        "secondary-a" => input::SelectAll, Some(GRID);
        "tab" => EditNext, Some(CELL);
        "shift-tab" => EditPrevious, Some(CELL);
        "up" => SelectUp, Some(CELL);
        "down" => SelectDown, Some(CELL);
        "backspace" => EditBackspace, Some(CELL);
    }
    if MAC {
        fixed! {
            "cmd-q" => Quit, None;
            "cmd-h" => HideApp, None;
            // Before the shortcut for the first page.
            "cmd-h" => HideApp, Some(WINDOW);
            "cmd-h" => HideApp, Some("Workspace > Input");
            "alt-cmd-h" => HideOthers, None;
            "cmd-m" => Minimize, None;
        }
    }
    cx.bind_keys(keys);

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &NewWindow, cx| crate::open_window(cx).detach());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Restart, cx| cx.restart());
    cx.on_action(|_: &ContactSupport, cx| {
        cx.open_url("https://github.com/naufalzhafran/selisik-app/issues/new/choose")
    });
    cx.on_action(|_: &ShowUserConfig, cx| {
        let state = State::get(cx);
        let path = state.data_dir.join("user.config.ini");
        if let Err(error) = selisik_core::config::Config::create_user_file(&state.data_dir) {
            tracing::error!("The configuration file could not be created: {error}");
        }
        cx.reveal_path(&path);
    });
    for (reset, step) in [(true, 0.), (false, 1.), (false, -1.)] {
        let zoom = move |cx: &mut App| {
            State::update_settings(cx, |settings| {
                let level = if reset {
                    0.
                } else {
                    settings.zoom_level + step
                };
                settings.zoom_level = level.clamp(-3., 5.);
            });
            selisik_ui::set_zoom(State::get(cx).settings().zoom_level, cx);
        };
        match (reset, step > 0.) {
            (true, _) => cx.on_action(move |_: &ZoomReset, cx| zoom(cx)),
            (_, true) => cx.on_action(move |_: &ZoomIn, cx| zoom(cx)),
            (_, false) => cx.on_action(move |_: &ZoomOut, cx| zoom(cx)),
        };
    }
    cx.on_action(|_: &PrivacyMode, cx| {
        State::update_settings(cx, |settings| {
            settings.privacy_mode = !settings.privacy_mode
        });
        update_menu_bar(cx);
    });
    cx.on_action(|_: &ConfirmUnsavedTabs, cx| {
        State::update_settings(cx, |settings| {
            settings.dont_confirm_window_close = !settings.dont_confirm_window_close;
        });
        update_menu_bar(cx);
    });
    update_menu_bar(cx);
}
