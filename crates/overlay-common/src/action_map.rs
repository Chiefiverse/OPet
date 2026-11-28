use petcore::assets::Manifest;
use petcore::behavior::AssetKey;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ActionMap {
    pub dbl: Option<AssetKey>,
    pub menu: Option<AssetKey>,
}

pub const EMPTY: ActionMap = ActionMap {
    dbl: None,
    menu: None,
};

pub fn parse(spec: &str) -> Result<ActionMap, String> {
    if spec.is_empty() {
        return Err("--action-map 值为空；期望形如 dbl=dance,menu=dance".into());
    }
    let mut map = ActionMap {
        dbl: None,
        menu: None,
    };
    for (i, segment) in spec.split(',').enumerate() {
        let segment = segment.trim();
        if segment.is_empty() {
            return Err(format!(
                "--action-map 第 {} 段为空（尾逗号或空节？）",
                i + 1
            ));
        }
        let eq_pos = segment.find('=').ok_or_else(|| {
            format!(
                "--action-map 段 \"{segment}\" 缺少 '='（期望 trigger=assetkey，trigger ∈ dbl|menu）"
            )
        })?;
        let trigger = &segment[..eq_pos];
        let value = &segment[eq_pos + 1..];

        if value.is_empty() {
            return Err(format!(
                "--action-map 段 \"{segment}\" 的动画名为空；可用：turn, react, dance"
            ));
        }

        let key = match AssetKey::parse_one_shot(value) {
            Some(k) => k,
            // 两条拒绝分开措辞，但"哪些键可用"只有 `parse_one_shot` 一把尺（与 IPC 同源）。
            None if AssetKey::from_key(value).is_some() => {
                return Err(format!(
                    "--action-map 动画 \"{value}\" 是循环动画，不能用作一次性叠加"
                ));
            }
            None => {
                return Err(format!(
                    "--action-map 未知动画 \"{value}\"；本批可用：turn, react, dance"
                ));
            }
        };

        match trigger {
            "dbl" => {
                if map.dbl.is_some() {
                    return Err(format!(
                        "--action-map 触发名 \"dbl\" 重复（第 {} 段）",
                        i + 1
                    ));
                }
                map.dbl = Some(key);
            }
            "menu" => {
                if map.menu.is_some() {
                    return Err(format!(
                        "--action-map 触发名 \"menu\" 重复（第 {} 段）",
                        i + 1
                    ));
                }
                map.menu = Some(key);
            }
            other => {
                return Err(format!(
                    "--action-map 未知触发 \"{other}\"；可用：dbl, menu"
                ));
            }
        }
    }
    Ok(map)
}

/// 路由到当前包没烘的动画 = 死映射：触发照样吃键，但屏上什么都不会发生。
/// 返回 `(触发名, 键)`；只判 [`Manifest::has`]，一家一份措辞（两家客户端逐字同句）。
pub fn dead_targets(map: ActionMap, manifest: &Manifest) -> Vec<(&'static str, AssetKey)> {
    [("dbl", map.dbl), ("menu", map.menu)]
        .into_iter()
        .filter_map(|(trigger, key)| match key {
            Some(k) if !manifest.has(k) => Some((trigger, k)),
            _ => None,
        })
        .collect()
}

/// 装载（含换本体）定稿后调一次。静默的死路由是"点了没反应"的只读行同族病——
/// 症状画在屏上、不报在编译器上，所以唯一防线是启动即点名。
pub fn warn_dead(map: ActionMap, manifest: &Manifest) {
    for (trigger, key) in dead_targets(map, manifest) {
        eprintln!(
            "action-map: {trigger}={} 但「{}」没烘这个动画 ⇒ 该触发不会有任何动画（换包后请对齐 --action-map 与资产）",
            key.as_str(),
            manifest.slug
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_slot_map_parses_and_names_its_keys() {
        let m = parse("dbl=dance,menu=dance").unwrap();
        assert_eq!(m.dbl, Some(AssetKey::Dance));
        assert_eq!(m.menu, Some(AssetKey::Dance));

        let m2 = parse("menu=react,dbl=turn").unwrap();
        assert_eq!(m2.dbl, Some(AssetKey::Turn));
        assert_eq!(m2.menu, Some(AssetKey::React));

        let m3 = parse("dbl=dance").unwrap();
        assert_eq!(m3.dbl, Some(AssetKey::Dance));
        assert_eq!(m3.menu, None);
    }

    #[test]
    fn every_bad_spec_is_named_and_never_defaulted() {
        // unknown asset key
        let e = parse("menu=dance2").unwrap_err();
        assert!(e.contains("dance2"), "error should name the bad value: {e}");

        // looping animation
        let e = parse("dbl=walk").unwrap_err();
        assert!(e.contains("walk"), "error should name the bad value: {e}");
        assert!(e.contains("循环"), "error should explain why: {e}");

        // unknown trigger
        let e = parse("bogus=dance").unwrap_err();
        assert!(
            e.contains("bogus"),
            "error should name the bad trigger: {e}"
        );

        // empty value
        let e = parse("dbl=").unwrap_err();
        assert!(e.contains("空"), "error about empty animation: {e}");

        // missing =
        let e = parse("dbl").unwrap_err();
        assert!(e.contains('='), "error mentions = sign: {e}");

        // empty string
        let e = parse("").unwrap_err();
        assert!(e.contains("空"), "error about empty spec: {e}");

        // trailing comma
        let e = parse("dbl=dance,").unwrap_err();
        assert!(e.contains("空"), "error about empty segment: {e}");

        // duplicate trigger
        let e = parse("dbl=turn,dbl=react").unwrap_err();
        assert!(e.contains("重复"), "error about duplicate: {e}");
    }

    /// 4 行小清单：只烘 idle+walk（循环键本来也进不了 map），`with_dance` 决定是否加 dance 行。
    fn probe_manifest(with_dance: bool) -> Manifest {
        let dance = if with_dance {
            r#", "dance": {"rows": [4], "fps": 12, "loop": false}"#
        } else {
            ""
        };
        let rows = if with_dance { 5 } else { 4 };
        Manifest::parse(&format!(
            r#"{{"format": 2, "slug": "probe", "sheet": "sheet.webp",
                "grid": {{"cols": 8, "rows": {rows}, "w": 4, "h": 4}},
                "states": {{"idle": {{"rows": [0, 1], "fps": 8, "loop": true}},
                  "walk": {{"rows": [2, 3], "fps": 8, "loop": true}}{dance}}},
                "anchor": {{"feet": [2, 3]}},
                "input_polygon": "auto_from_alpha"}}"#
        ))
        .expect("探针清单应当合法")
    }

    #[test]
    fn a_mapping_to_an_unbaked_key_is_reported_dead() {
        let m = probe_manifest(false);
        let map = parse("dbl=dance,menu=react").unwrap();
        let dead = dead_targets(map, &m);
        assert_eq!(
            dead,
            vec![("dbl", AssetKey::Dance), ("menu", AssetKey::React)],
            "没烘的两条都要点名，且出处带触发名"
        );
        // 烘了 dance ⇒ 只剩 react 一条。
        let baked = probe_manifest(true);
        assert_eq!(dead_targets(map, &baked), vec![("menu", AssetKey::React)]);
    }

    #[test]
    fn a_live_map_reports_no_dead_targets() {
        let m = probe_manifest(true);
        assert!(dead_targets(parse("dbl=dance").unwrap(), &m).is_empty());
        assert!(
            dead_targets(EMPTY, &probe_manifest(false)).is_empty(),
            "没路由就没死路由"
        );
    }

    /// "非循环才可一次性"这条规则自本批起只有一份（`AssetKey::parse_one_shot`）——
    /// IPC `pet.oneshot` 与 `--action-map` 若各拿一把尺，就会出现"ctl 能点、CLI 拒收"的谎。
    #[test]
    fn the_action_map_and_ipc_share_one_usable_set() {
        use petcore::behavior::AssetKey as K;
        for k in K::ALL {
            assert_eq!(
                K::parse_one_shot(k.as_str()).is_some(),
                parse(&format!("dbl={}", k.as_str())).is_ok(),
                "{k:?} 在 action-map 与 parse_one_shot 两边口径不一致"
            );
        }
    }
}
