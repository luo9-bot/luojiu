use super::renumber_group_images;

#[test]
fn renumbers_plain_placeholders_globally_and_keeps_sticker_desc() {
    let mut next = 0;
    let first = renumber_group_images("[图片1] [图片2] 看这个", &mut next);
    assert_eq!(first, "[图片1] [图片2] 看这个");
    let second = renumber_group_images("[图片1]\n[表情包: [照片] 描述]", &mut next);
    assert_eq!(second, "[图片3]\n[表情包: [照片] 描述]");
    assert_eq!(next, 3);
}
