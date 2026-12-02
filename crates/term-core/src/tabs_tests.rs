//! 制表位表的判据：默认每 8 列、`CSI g` 的 0 / 3 语义、`ESC H` 设位、边界钳制。

use crate::tabs::TabStops;

fn stops_of(t: &TabStops) -> Vec<usize> {
    t.flags()
        .iter()
        .enumerate()
        .filter(|(_, on)| **on)
        .map(|(c, _)| c)
        .collect()
}

#[test]
fn the_default_table_is_every_eighth_column() {
    let t = TabStops::default_for(24);
    assert_eq!(stops_of(&t), vec![0, 8, 16]);
}

#[test]
fn clear_all_then_next_lands_on_the_last_column() {
    let mut t = TabStops::default_for(20);
    t.clear_all();
    assert_eq!(t.next(0, 1), 19, "全清后没有位可跳，停在最后一列");
    assert_eq!(t.prev(19, 1), 0, "全清后没有位可退，停在第一列");
}

#[test]
fn esc_h_sets_a_stop_that_is_not_multiple_of_eight() {
    let mut t = TabStops::default_for(20);
    t.set(3);
    assert_eq!(t.next(0, 1), 3, "先到自定义位");
    assert_eq!(t.next(3, 1), 8, "自定义位之后仍按表走");
    assert_eq!(t.prev(9, 1), 8);
    assert_eq!(t.prev(3, 1), 0);
}

#[test]
fn clear_current_only_drops_the_stop_under_the_cursor() {
    let mut t = TabStops::default_for(16);
    t.clear_current(8);
    assert_eq!(stops_of(&t), vec![0]);
    // 其它列没被动。
    t.set(5);
    assert!(t.flags()[5]);
}

#[test]
fn skipping_several_tabs_walks_the_table() {
    let mut t = TabStops::default_for(40);
    t.set(3);
    // 从 0 出发跳 2 个位：3 → 8。
    assert_eq!(t.next(0, 2), 8);
    assert_eq!(t.next(4, 1), 8);
    // 位不够跳时停在最后一列，不回绕。
    t.clear_all();
    t.set(3);
    assert_eq!(t.next(0, 5), 39);
    // 反向同理。
    t.set(2);
    assert_eq!(t.prev(10, 1), 3);
    assert_eq!(t.prev(10, 2), 2);
    assert_eq!(t.prev(10, 9), 0);
}

#[test]
fn out_of_range_columns_are_clamped() {
    let mut t = TabStops::default_for(10);
    t.set(999); // 列宽之外：无操作
    assert_eq!(t.flags().len(), 10);
    assert_eq!(t.next(999, 1), 9);
    assert_eq!(t.prev(999, 1), 8);
}

#[test]
fn resize_keeps_user_stops_and_extends_with_the_default_period() {
    let mut t = TabStops::default_for(10);
    t.set(3);
    t.clear_current(8);
    assert!(t.flags()[3]);
    assert!(!t.flags()[8]);
    t.resize(24);
    assert!(t.flags()[3], "变宽不能抹掉用户的位");
    assert!(!t.flags()[8], "变宽也不能把清掉的位加回来");
    // 新列按默认周期补齐。
    assert_eq!(stops_of(&t), vec![0, 3, 16]);
    let mut narrow = t.clone();
    narrow.resize(4);
    assert_eq!(narrow.flags().len(), 4);
}