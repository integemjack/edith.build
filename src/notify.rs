//! 系统的通知（同 Friday）：没看着窗口时，有会话在等你、做完了，助手主动跟你说了什么，远程终端里的命令跑完了，弹一条；点了就到那里。
//! 同一段会话只留最新的一条。要不要弹、响不响在系统的设置里管；弹不了的（没给权限、桌面不管这个）图标照样跳。
//! macOS 走 UserNotifications，Windows 走 Toast，Linux 走 org.freedesktop.Notifications。

use std::sync::{Mutex, OnceLock};

use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::places::Place;

type Post = EventLoopProxy<(u32, UserEvent)>;

/// 点了到哪：会话在哪个目录（没有的是还没连上的本机）、哪一段；空的是助手页
#[derive(Clone, PartialEq, Debug)]
pub struct To {
    pub place: Option<Place>,
    pub id: String,
    /// id 是那里的一个终端，不是会话
    pub shell: bool,
}

static POST: OnceLock<Post> = OnceLock::new();
/// 弹过的；第几个就是它的编号
static SENT: Mutex<Vec<To>> = Mutex::new(Vec::new());

/// 截图、量速度的不弹
pub fn start(post: Post) {
    #[cfg(windows)]
    os::listen(post.clone());
    let _ = POST.set(post);
}

/// 点了第几条
pub fn of(n: &str) -> Option<To> {
    SENT.lock().unwrap().get(n.parse::<usize>().ok()?).cloned()
}

fn number(to: To) -> usize {
    let mut sent = SENT.lock().unwrap();
    sent.iter().position(|t| *t == to).unwrap_or_else(|| {
        sent.push(to);
        sent.len() - 1
    })
}

/// 一行放得下的：换行、连着的空白并成一个
pub fn short(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > most { text.chars().take(most).chain(['…']).collect() } else { text }
}

/// 弹一条；标题是哪段会话，words 是怎么了。图标还要不要跳
pub fn show(title: &str, words: &str, to: To) -> bool {
    eprintln!("通知：{title}｜{words}");
    let Some(post) = POST.get() else { return true };
    let title = if title.trim().is_empty() { "没有标题".into() } else { short(title, 60) };
    os::show(&title, &short(words, 200), number(to), post)
}

#[cfg(target_os = "linux")]
pub use os::token;

fn picked(post: &Post, n: &str) {
    let _ = post.send_event((0, UserEvent::Tray(format!("notice:{n}"))));
}

#[cfg(target_os = "macos")]
mod os {
    use std::sync::{LazyLock, Once};

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{AnyThread, class, define_class, msg_send};
    use objc2_foundation::{NSBundle, NSError, NSString};

    use super::{POST, Post, picked};

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    /// UNAuthorizationOptionSound | Alert；UNNotificationPresentationOptionSound | List | Banner
    const ASK: usize = 2 | 4;
    const SHOWN: usize = 2 | 8 | 16;

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "EdithNotices"]
        struct Notices;

        impl Notices {
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn clicked(&self, _center: &AnyObject, response: &AnyObject, done: &DynBlock<dyn Fn()>) {
                let id: Retained<NSString> = unsafe {
                    let notice: Retained<AnyObject> = msg_send![response, notification];
                    let request: Retained<AnyObject> = msg_send![&notice, request];
                    msg_send![&request, identifier]
                };
                if let Some(post) = POST.get() {
                    picked(post, &id.to_string());
                }
                done.call(());
            }

            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn shown(&self, _center: &AnyObject, _notice: &AnyObject, done: &DynBlock<dyn Fn(usize)>) {
                done.call((SHOWN,));
            }
        }
    );

    // 没有成员，只是收两个回话
    unsafe impl Send for Notices {}
    unsafe impl Sync for Notices {}

    static HEARS: LazyLock<Retained<Notices>> = LazyLock::new(|| unsafe { msg_send![Notices::alloc(), init] });

    fn center() -> Retained<AnyObject> {
        unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
    }

    pub fn show(title: &str, words: &str, n: usize, _: &Post) -> bool {
        // 直接跑的程序文件不是 .app，一问系统就崩
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return true;
        }
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            let _: () = msg_send![&center(), setDelegate: &**HEARS];
        });
        let (title, words) = (title.to_string(), words.to_string());
        // 头一次系统会问让不让，答过的马上回来
        let answered = RcBlock::new(move |yes: Bool, why: *mut NSError| {
            if !yes.as_bool() {
                if let Some(why) = unsafe { why.as_ref() } {
                    eprintln!("弹不了通知：{}", why.localizedDescription());
                }
                return;
            }
            unsafe {
                let content: Retained<AnyObject> = msg_send![class!(UNMutableNotificationContent), new];
                let sound: Retained<AnyObject> = msg_send![class!(UNNotificationSound), defaultSound];
                let _: () = msg_send![&content, setTitle: &*NSString::from_str(&title)];
                let _: () = msg_send![&content, setBody: &*NSString::from_str(&words)];
                let _: () = msg_send![&content, setSound: &*sound];
                let none: Option<&AnyObject> = None;
                let request: Retained<AnyObject> =
                    msg_send![class!(UNNotificationRequest), requestWithIdentifier: &*NSString::from_str(&n.to_string()), content: &*content, trigger: none];
                let done: Option<&DynBlock<dyn Fn(*mut NSError)>> = None;
                let _: () = msg_send![&center(), addNotificationRequest: &*request, withCompletionHandler: done];
            }
        });
        unsafe {
            let _: () = msg_send![&center(), requestAuthorizationWithOptions: ASK, completionHandler: &*answered];
        }
        true
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE};
    use windows::Win32::UI::Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA};
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::{BOOL, GUID, HSTRING, IUnknown, Interface, PCWSTR, Ref, Result, implement};

    use super::{Post, picked};
    use crate::UserEvent;
    use crate::setup::windows as reg;

    /// 点了通知，系统来叫这个：只有它叫的时候才准窗口到前面（通知自己的 Activated 不给）。程序没开着时系统先把它开起来
    #[implement(INotificationActivationCallback)]
    struct Bell(Post);

    impl INotificationActivationCallback_Impl for Bell_Impl {
        fn Activate(&self, _: &PCWSTR, said: &PCWSTR, _: *const NOTIFICATION_USER_INPUT_DATA, _: u32) -> Result<()> {
            let said = unsafe { said.to_string() }.unwrap_or_default();
            // 上次开着时弹的，编号对不上了：打开就行
            match said.split_once(':').filter(|(who, _)| *who == std::process::id().to_string()) {
                Some((_, n)) => picked(&self.0, n),
                None => drop(self.0.send_event((0, UserEvent::Tray("show".into())))),
            }
            Ok(())
        }
    }

    #[implement(IClassFactory)]
    struct Door(Post);

    impl IClassFactory_Impl for Door_Impl {
        fn CreateInstance(&self, _: Ref<IUnknown>, kind: *const GUID, out: *mut *mut c_void) -> Result<()> {
            unsafe { INotificationActivationCallback::from(Bell(self.0.clone())).query(kind, out).ok() }
        }

        fn LockServer(&self, _: BOOL) -> Result<()> {
            Ok(())
        }
    }

    pub fn listen(post: Post) {
        std::thread::spawn(move || {
            let on = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().and_then(|_| CoRegisterClassObject(&reg::BELL, &IClassFactory::from(Door(post)), CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)) };
            if let Err(e) = on {
                return eprintln!("点了通知到不了这里：{}", e.message());
            }
            loop {
                std::thread::park();
            }
        });
    }

    pub fn show(title: &str, words: &str, n: usize, _: &Post) -> bool {
        let (title, words) = (title.to_string(), words.to_string());
        // 系统的通知服务起得慢时不拖住窗口
        std::thread::spawn(move || {
            if let Err(e) = put(&title, &words, n) {
                eprintln!("弹不了通知：{}", e.message());
            }
        });
        true
    }

    fn put(title: &str, words: &str, n: usize) -> Result<()> {
        reg::name_notices();
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(format!("<toast launch=\"{}:{n}\"><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual></toast>", std::process::id())))?;
        let lines = xml.GetElementsByTagName(&HSTRING::from("text"))?;
        for (i, text) in [title, words].into_iter().enumerate() {
            lines.Item(i as u32)?.SetInnerText(&HSTRING::from(text))?;
        }
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from(n.to_string()))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(reg::NOTICES))?.Show(&toast)
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex, OnceLock};

    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value;

    use super::{Post, picked};

    type Notice = (String, String, usize);

    /// 点了一条，桌面给的条子：凭它窗口才到得了前面
    static TOKEN: Mutex<Option<String>> = Mutex::new(None);

    pub fn token() -> Option<String> {
        TOKEN.lock().unwrap().take()
    }

    /// GNOME 上叫图标跳，它自己又弹一条「EDITH 已就绪」：弹得了就不跳了
    pub fn show(title: &str, words: &str, n: usize, post: &Post) -> bool {
        static TO: OnceLock<Sender<Notice>> = OnceLock::new();
        let to = TO.get_or_init(|| {
            let (tx, rx) = channel();
            let post = post.clone();
            std::thread::spawn(move || {
                if let Err(e) = follow(rx, post) {
                    eprintln!("弹不了通知：{e}");
                }
            });
            tx
        });
        to.send((title.into(), words.into(), n)).is_err()
    }

    fn follow(all: Receiver<Notice>, post: Post) -> zbus::Result<()> {
        let bus = Connection::session()?;
        let desk = Proxy::new(&bus, "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications")?;
        // 桌面给的编号 → 我们的
        let up: Arc<Mutex<HashMap<u32, usize>>> = Arc::default();
        let (said, seen) = (desk.receive_all_signals()?, up.clone());
        std::thread::spawn(move || {
            for one in said {
                let Ok((id, word)) = one.body().deserialize::<(u32, String)>() else { continue };
                let Some(n) = seen.lock().unwrap().get(&id).copied() else { continue };
                match one.header().member().map(|m| m.as_str()) {
                    Some("ActivationToken") => *TOKEN.lock().unwrap() = Some(word),
                    Some("ActionInvoked") => picked(&post, &n.to_string()),
                    _ => {}
                }
            }
        });
        // 有的桌面把正文当标记读：尖括号、& 写成它认的
        let marks = desk.call::<_, _, Vec<String>>("GetCapabilities", &()).is_ok_and(|all| all.iter().any(|c| c == "body-markup"));
        let hints: HashMap<&str, Value> = HashMap::from([("desktop-entry", "edith-desktop".into())]);
        for (title, words, n) in all {
            let words = if marks { words.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { words };
            let old = up.lock().unwrap().iter().find(|(_, v)| **v == n).map_or(0, |(id, _)| *id);
            let id: u32 = desk.call("Notify", &("EDITH", old, "edith-desktop", &title, &words, ["default", "打开"].as_slice(), &hints, -1i32))?;
            up.lock().unwrap().insert(id, n);
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod os {
    pub fn show(_: &str, _: &str, _: usize, _: &super::Post) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_number_for_one_conversation() {
        let to = |id: &str| To { place: Some(Place { host: None, dir: "/notify-test".into() }), id: id.into(), shell: false };
        let (a, b) = (number(to("a")), number(to("b")));
        assert!(a != b && number(to("a")) == a);
        assert_eq!((of(&b.to_string()), of("99999"), of("x")), (Some(to("b")), None, None));
        assert_eq!(short(" 一 二\n\n三  四五六 ", 7), "一 二 三 四…");
    }
}
