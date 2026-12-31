use super::*;

#[test]
fn scaled_pelorus_rect_must_agree_with_the_active_client_or_the_verified_qt_root() {
    let (mut d, main, mut child) = muted_room();
    let rect = json!([1003, 273, 2040, 692]);
    d["windows"][1]["rect"] = rect.clone();
    d["windows"][1]["protocol"] = json!("x11");
    child["rect"] = rect.clone();
    child["tree"]["bounds"] = geometry(1003, 273, 1360, 461);
    let list = &mut child["tree"]["children"][3];
    list["bounds"] = geometry(1004, 354, 1358, 239);
    list["children"] = json!([control("list item", "好的", geometry(1004, 513, 1358, 80))]);
    let main = Frame::parse(Window::parse(&d).unwrap(), &main).unwrap();
    let win = main.window.room(&d, "演练甲群").unwrap().unwrap();
    let session = main.session("演练甲群").unwrap();
    let q = Quote {
        sender: "小禾".into(),
        text: "好的".into(),
    };
    let native = json!({"pid":400,"xid":41,"title":"演练甲群","rect":[1003,273,1360,461]});
    let map = |proof: Value| Frame::project_on(win.clone(), &child, Some(session), Some(proof));
    assert!(win.placement(&child).is_some());
    let mapped = map(native.clone()).unwrap();
    assert!(win.require_same(&mapped.window).is_ok());
    let (at, query) = mapped.quote_point(&child, &q).unwrap();
    assert_eq!(query["anchor"], json!([1090, 560]));
    assert_eq!(at, [1090, 560]);
    let mut popup = json!({"ok":true,"kind":"quote","pid":400,"count":1,"native":native,
        "rect":query["rect"],"anchor":query["anchor"],"popup":[1090,560,162,360],
        "item":[1095,840,152,33],"copy":[1095,565,152,33],"x":1171,"y":856});
    assert_eq!(mapped.menu_point(&query, &popup).unwrap(), [1171, 856]);
    popup["native"]["xid"] = json!(42);
    assert!(mapped.menu_point(&query, &popup).is_err());
    let mut scaled = native.clone();
    scaled["rect"] = rect;
    let real_dpi = map(scaled).unwrap();
    assert_eq!(real_dpi.quote_point(&child, &q).unwrap().0, [1134, 705]);
    for (key, v) in [
        ("pid", json!(401)),
        ("title", json!("演练乙群")),
        ("xid", json!(0)),
        ("rect", json!([1004, 273, 1360, 461])),
        ("rect", json!([1003, 273, 1400, 480])),
    ] {
        let mut invalid = native.clone();
        invalid[key] = v;
        assert!(map(invalid).is_err());
    }
}

#[test]
fn quote_menu_may_slide_above_the_panel_of_its_own_output_only() {
    let (mut d, main, mut child) = muted_room();
    let bounds = json!([1720, 0, 1720, 1218]);
    d["windows"][1]["rect"] = bounds.clone();
    d["windows"][1]["protocol"] = json!("x11");
    d["windows"][1]["output"] = json!(0);
    d["outputs"] = json!([{"id":0,"rect":[0,0,3440,1270],"workarea":[0,0,3440,1218]}]);
    child["rect"] = bounds;
    child["tree"]["bounds"] = geometry(1720, 0, 1720, 1218);
    let list = &mut child["tree"]["children"][3];
    list["bounds"] = geometry(1721, 81, 1718, 1000);
    list["children"] = json!([control("list item", "好的", geometry(1721, 997, 1718, 80))]);
    let main = Frame::parse(Window::parse(&d).unwrap(), &main).unwrap();
    let frame = |d: &Value| {
        let win = main.window.room(d, "演练甲群").unwrap().unwrap();
        Frame::project(win, &child, main.session("演练甲群").ok()).unwrap()
    };
    let f = frame(&d);
    let q = Quote {
        sender: "小禾".into(),
        text: "好的".into(),
    };
    let (at, query) = f.quote_point(&child, &q).unwrap();
    assert_eq!(at, [1807, 1044]);
    assert_eq!(query["workarea"], json!([0, 0, 3440, 1218]));
    let popup = json!({"ok":true,"kind":"quote","pid":400,"count":1,
        "rect":query["rect"],"anchor":query["anchor"],"popup":[1807,860,162,360],
        "workarea":query["workarea"],"item":[1812,1140,152,33],"copy":[1812,865,152,33],"x":1888,"y":1156});
    assert_eq!(f.menu_point(&query, &popup).unwrap(), [1888, 1156]);
    for (k, v) in [
        ("popup", json!([1807, 860, 162, 350])),
        ("workarea", json!([0, 0, 3440, 1270])),
        ("pid", json!(444)),
        ("copy", json!([1812, 1140, 152, 33])),
        ("anchor", json!([1807, 1043])),
    ] {
        let mut invalid = popup.clone();
        invalid[k] = v;
        assert!(f.menu_point(&query, &invalid).is_err());
    }
    for outputs in [
        json!([]),
        json!([d["outputs"][0], d["outputs"][0]]),
        json!([{"id":0,"rect":[0,0,3440,1080],"workarea":[0,0,3440,1218]}]),
        json!([{"id":1,"rect":[0,0,3440,1270],"workarea":[0,0,3440,1218]}]),
    ] {
        d["outputs"] = outputs;
        let uncertain = frame(&d);
        assert!(uncertain.window.require_same(&f.window).is_err());
        assert!(uncertain.menu_point(&query, &popup).is_err());
        let (_, q2) = uncertain.quote_point(&child, &q).unwrap();
        let mut without = popup.clone();
        without.as_object_mut().unwrap().remove("workarea");
        assert!(uncertain.menu_point(&q2, &without).is_err());
    }
}

#[tokio::test]
async fn late_menu_is_only_reread_and_never_reclicks_or_resends() {
    for code in ["popup", "not_found", "ambiguous", "geometry", "persistent"] {
        let (driver, shared) = local().await;
        {
            let mut s = shared.lock().unwrap();
            s.popup_pending = if code == "persistent" { 5 } else { 2 };
            s.popup_code = if code == "persistent" {
                "popup".into()
            } else {
                code.into()
            };
        }
        let rev = crate::workspace::revision(&driver.snapshot().await.unwrap());
        let q = Quote {
            sender: "小禾".into(),
            text: "好的".into(),
        };
        let result = driver.send_bound("演练甲群", "收到", &rev, Some(&q)).await;
        let s = shared.lock().unwrap();
        let ok = matches!(code, "popup" | "not_found");
        assert_eq!(s.menu_reads, if ok || code == "persistent" { 3 } else { 1 });
        assert_eq!(
            s.actions
                .iter()
                .filter(|v| v["arguments"]["button"] == "right")
                .count(),
            1
        );
        assert_eq!(
            s.actions.iter().filter(|v| v["name"] == "type").count(),
            usize::from(ok)
        );
        assert_eq!(
            s.actions
                .iter()
                .filter(|v| v["arguments"]["keys"] == "Return")
                .count(),
            usize::from(ok)
        );
        if ok {
            assert_eq!(result.unwrap()["confirmed"], true);
        } else {
            assert!(crate::desktop::quote_failure(&result.unwrap_err()).is_some());
        }
    }
}
