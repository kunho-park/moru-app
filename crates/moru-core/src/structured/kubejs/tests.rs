use super::{dynamic_candidates, extract, scan};
use crate::handlers::Handler;
use crate::parsers::Entries;

const JS: &str = "kubejs/startup_scripts/items.js";
const TS: &str = "kubejs/startup_scripts/items.TS";
const CLIENT: &str = "kubejs/client_scripts/shop.js";
const SERVER: &str = "kubejs/server_scripts/shop.js";

fn entries<const N: usize>(fields: [(&str, &str); N]) -> Entries {
    fields
        .into_iter()
        .map(|(key, text)| (key.to_owned(), text.to_owned()))
        .collect()
}

fn apply(path: &str, script: &[u8], translated: &Entries) -> Result<Vec<u8>, String> {
    crate::structured::written(Handler::KubeJsDisplayName, path, script, translated)
}

#[test]
fn extracts_literal_calls_in_source_order_not_comments_or_expressions() {
    let source = r#"
const clean = raw.replace(/'/g, "")
const example = "event.create('test').displayName('Not a call')"
const regex = /[.]displayName\('example'\)/
StartupEvents.registry('item', event => {
    event.create('shop').displayName('Premium Shop').displayName("Superior Shop")
    event.create(`orb_${orb}`).displayName(`Orb of ${orb.toUpperCase()}`)
    event.create('after_dynamic').displayName('Next Name')
    event.create('untouched').displayName(Component.translatable('item.mod.kept'))
    event.create('badge').texture('kubejs:badge').displayName(Text.literal('Workshop Badge').gold())
    event.create('concat').displayName('Ticket ' + number)
    event.create('multi').displayName('Ticket', other)
    event.create('computed')['displayName']('Other Item')
    event.create('comma').displayName('Trailing Comma',)
    event.create('trivia').displayName(/* note */ 'With Comment')
    // event.create('old').displayName('Commented')
    /* event.create('old2').displayName('Commented Too') */
})
"#;
    let extracted = extract(JS, source.as_bytes()).unwrap();
    assert_eq!(
        extracted,
        entries([
            ("display_name.0001", "Premium Shop"),
            ("display_name.0002", "Superior Shop"),
            ("display_name.0004", "Next Name"),
            ("display_name_component.0001", "Workshop Badge"),
            ("display_name_component.0002", "Trailing Comma"),
            ("display_name_component.0003", "With Comment"),
        ])
    );
    let output = apply(
        JS,
        source.as_bytes(),
        &entries([("display_name.0002", "상급 상점")]),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(output).unwrap(),
        source.replacen("Superior Shop", "상급 상점", 1)
    );
}

#[test]
fn typescript_preserves_byte_offsets_and_leaves_interpolation_opaque() {
    let source = concat!(
        "const name: string = '별빛'\r\n",
        "StartupEvents.registry('item', (event: RegistryEvent) => {\r\n",
        "  const shop = event.create('shop')\r\n",
        "  shop.displayName(\"星の店\").texture('pack:star')\r\n",
        "  event.create('orb').displayName(`Orb of ${name.toUpperCase()}`)\r\n",
        "})\r\n",
    );
    let translated = entries([
        ("display_name.0001", "상급 상점 \"별\""),
        ("display_name.0002", "${name.toUpperCase()}의 오브"), // Stale entry must not modify code.
    ]);
    let output = apply(TS, source.as_bytes(), &translated).unwrap();
    let expected = source.replacen("星の店", r#"상급 상점 \"별\""#, 1);
    assert_eq!(output, expected.as_bytes());
    assert_eq!(
        dynamic_candidates(TS, &output).unwrap(),
        ["line 5: display_name — interpolated template"]
    );
    assert_eq!(
        apply(TS, source.as_bytes(), &Entries::new()).unwrap(),
        source.as_bytes()
    );
}

#[test]
fn legacy_raw_escapes_round_trip_and_new_ones_stay_in_the_literal() {
    let source = r#"
StartupEvents.registry('item', event => {
const id = 'moru:shop';
event.create(id).displayName('It\'s Mine');
event.create('slash').displayName('Slash Shop');
event.create('multiline').displayName('Newline Shop');
event.create('tick').displayName(`Tick Shop`);
});
"#;
    assert_eq!(
        extract(JS, source.as_bytes()).unwrap()["display_name.0001"],
        r"It\'s Mine"
    );
    let output = apply(
        JS,
        source.as_bytes(),
        &entries([
            ("display_name.0001", r"It\'s 내꺼"),
            ("display_name.0002", "상점\\"),
            ("display_name.0003", "고급\n상점\r끝\u{2028}다음"),
            ("display_name.0004", "`고급` 상점"),
        ]),
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains(r".displayName('It\'s 내꺼')"));
    assert!(output.contains(r".displayName('상점\\')"));
    assert!(output.contains(r".displayName('고급\n상점\r끝\u2028다음')"));
    assert!(output.contains(r".displayName(`\`고급\` 상점`)"));
}

#[test]
fn rejects_new_template_interpolation_and_changed_format_codes() {
    let source =
        b"StartupEvents.registry('item', e => e.create('x').displayName(`Literal %1$s Text`))";
    for (invalid, reason) in [
        ("이름", "markup %1$s dropped (1x)"),
        ("%2$s 이름", "markup %1$s dropped (1x)"),
        ("%1$s 이름 ${guard()}", "markup ${guard()} added"),
        ("%1$s 이름 ${guard(", "markup ${ added"),
        // An escape without its digits stops the whole script.
        (r"%1$s \u12 이름", "text reads as code here"),
        (r"%1$s \x4 이름", "text reads as code here"),
        (r"%1$s \u{} 이름", "text reads as code here"),
    ] {
        let error = apply(JS, source, &entries([("display_name.0001", invalid)])).unwrap_err();
        assert!(
            error.starts_with("display_name.0001: ") && error.contains(reason),
            "{invalid}: {error}"
        );
    }
    for fine in [r"%1$s \u0041", r"%1$s \x41", r"%1$s \\u"] {
        apply(JS, source, &entries([("display_name.0001", fine)])).unwrap();
    }
    let rewritten = apply(JS, source, &entries([("display_name.0001", "`%1$s` 이름")])).unwrap();
    assert!(
        String::from_utf8(rewritten)
            .unwrap()
            .contains(r"`\`%1$s\` 이름`")
    );
}

#[test]
fn interpolated_display_name_is_opaque_without_renumbering() {
    let source = r#"
StartupEvents.registry('item', event => {
event.create('dynamic').displayName(`Badge ${render({id: 'moru:blue'})}`);
const ignored = `Inside ${event.create('ignored').displayName('Code')}`;
event.create('safe').displayName('Next Name');
});
"#;
    assert_eq!(
        extract(JS, source.as_bytes()).unwrap(),
        entries([("display_name.0002", "Next Name")])
    );
    let output = apply(
        JS,
        source.as_bytes(),
        &entries([
            ("display_name.0001", "No Code"),
            ("display_name.0002", "다음 이름"),
        ]),
    )
    .unwrap();
    assert_eq!(
        output,
        source.replacen("Next Name", "다음 이름", 1).as_bytes()
    );
}

#[test]
fn empty_eligible_set_is_not_a_syntax_error() {
    let no_literal = b"StartupEvents.registry('item', e => e.create('id').displayName(Component.translatable('item.mod.name')));";
    assert!(extract(JS, no_literal).unwrap().is_empty());
    for malformed in [
        b"event.create('id').displayName('unterminated".as_slice(),
        b"\xff",
    ] {
        assert!(extract(JS, malformed).is_err());
        assert!(apply(JS, malformed, &Entries::new()).is_err());
    }
}

#[test]
fn extracts_only_documented_tooltip_and_viewer_arguments() {
    let source = r#"
ItemEvents.tooltip(hints => {
  hints.add(['moru:coin', 'moru:scrip'], ['Redeem at the counter.', Text.gray('Not refundable.')])
  hints.addToAll('Sample fixtures only.')
  hints.addAdvanced('moru:stamp', function (item, advanced, lines) {
    if (hints.shift) lines.add(1, Component.literal('Valid all day.').italic())
    else lines.set(1, [Text.gold('Hold Shift'), ' to check hours.'])
    lines.remove('Removal criterion')
    item.setHoverName(Text.string('Stamped Pass'))
  })
})
ItemEvents.modifyTooltips(info => {
  info.add('moru:coupon', {shift: true}, ['Offer changes weekly.'])
  info.modify('moru:coupon', tools => {
    tools.removeText(Text.of('Search criterion'))
    tools.insert(1, Text.of('One per visitor.').color(0xDABCAA))
    tools.add([Text.darkGreen('Keep the receipt.')])
  })
})
ItemEvents.dynamicTooltips('moru:rental', info => {
  info.add(['Rentals close at dusk.'])
})
JEIEvents.information(info => info.addItem('moru:badge', ['Available at the town hall.']))
RecipeViewerEvents.addInformation('fluid', info => info.add('moru:ink', [Text.of('Refillable ink.')]))
onEvent('jei.information', info => info.add('moru:stamps', ['Available at the newsstand.']))
JEIEvents.addItems(info => info.add('moru:pack'))
JEIEvents.information(hints => hints.addFluid('moru:juice', ['Stored in glass jars.']))
ServerEvents.tags('item', e => e.add('moru:passes', 'moru:pass'))
"#;
    let (actual, review) = scan(CLIENT, source.as_bytes()).unwrap();
    assert_eq!(
        actual,
        entries([
            ("tooltip.0001", "Redeem at the counter."),
            ("tooltip.0002", "Not refundable."),
            ("tooltip.0003", "Sample fixtures only."),
            ("tooltip.0004", "Valid all day."),
            ("tooltip.0005", "Hold Shift"),
            ("tooltip.0006", " to check hours."),
            ("item_name.0001", "Stamped Pass"),
            ("tooltip.0007", "Offer changes weekly."),
            ("tooltip.0008", "One per visitor."),
            ("tooltip.0009", "Keep the receipt."),
            ("tooltip.0010", "Rentals close at dusk."),
            ("viewer_info.0001", "Available at the town hall."),
            ("viewer_info.0002", "Refillable ink."),
            ("viewer_info.0003", "Available at the newsstand."),
            ("viewer_info.0004", "Stored in glass jars."),
        ])
    );
    assert!(review.is_empty());
    let rewritten = apply(
        CLIENT,
        source.as_bytes(),
        &entries([
            ("tooltip.0005", "Shift를 누르면"),
            ("item_name.0001", "도장 찍힌 이용권"),
            ("viewer_info.0002", "다시 채울 수 있는 잉크예요."),
        ]),
    )
    .unwrap();
    let expected = source
        .replace("Hold Shift", "Shift를 누르면")
        .replace("Stamped Pass", "도장 찍힌 이용권")
        .replace("Refillable ink.", "다시 채울 수 있는 잉크예요.");
    assert_eq!(rewritten, expected.as_bytes());
}

#[test]
fn finds_shop_labels_status_and_chat_without_touching_actions_or_keys() {
    let source = r#"
ItemEvents.rightClicked('moru:ticket', ({ player: buyer, item }) => {
  const held = buyer.mainHandItem
  held.setHoverName(Text.gold('Evening Ticket'))
  item.hoverName = Text.literal('Night Ticket')
  buyer.give(Item.of('moru:coin').withName('Town Coin'))
  buyer.tell(Text.red('Sorry, we are sold out.').bold().append(' Try again tomorrow.')
    .hover(Component.literal('Ask at the counter.')).clickRunCommand('/shop open'))
  buyer.displayClientMessage(Component.string('The shop is open.'), true)
  buyer.statusMessage = Text.of('Come back tomorrow.')
  buyer.notify('Market Notice', Text.of('New stock arrived.'))
  buyer.tell(Text.of({text: 'Pick up your order.', extra: [' The staff will help.'], click: 'copy:ABC'}))
  buyer.tell(Text.translatable('gui.moru.shop_error', 'moru:coin'))
  buyer.tell('https://example.invalid/pay')
  buyer.tell('Open https://example.invalid/pay')
  buyer.tell('moru:coin')
  buyer.tell('error.moru.stock')
  buyer.tell('/shop open')
  buyer.runCommand('say Hidden command text')
  buyer.persistentData.putString('error', 'Hidden stored value')
  buyer.paint({
    stock: {type: 'text', text: 'Fresh produce', draw: 'always'},
    icon: {type: 'item', item: 'moru:coin', customText: 'Half price'},
    background: {type: 'rectangle', texture: 'moru:panel.png', text: 'Not a text object'}
  })
})
PlayerEvents.decorateChat(event => event.setMessage(Text.of('Town square greeting')))
ServerEvents.loaded(event => event.server.tell('The market is ready.'))
StartupEvents.registry('menu', menus => {
  menus.create('night_market').addSlot(0, 0).button(new Rectangle(0, 0, 20, 20), Text.of('Buy ticket'), button => {})
})
onEvent('ui.main_menu', event => event.replace(ui => {
  ui.button(widget => {
    widget.name = 'Enter market'
    widget.action = 'https://example.invalid/market'
  })
  ui.label(widget => {
    widget.name = Text.aqua('Market of Stars')
  })
}))
MenuScreens.create('moru:night_market', Minecraft.instance, 1000, Text.string('Night Market'))
"#;
    let actual = extract(SERVER, source.as_bytes()).unwrap();
    assert_eq!(
        actual,
        entries([
            ("item_name.0001", "Evening Ticket"),
            ("item_name.0002", "Night Ticket"),
            ("item_name.0003", "Town Coin"),
            ("chat.0001", "Sorry, we are sold out."),
            ("chat.0002", " Try again tomorrow."),
            ("chat.0003", "Ask at the counter."),
            ("status.0001", "The shop is open."),
            ("status.0002", "Come back tomorrow."),
            ("notification.0001", "Market Notice"),
            ("notification.0002", "New stock arrived."),
            ("chat.0004", "Pick up your order."),
            ("chat.0005", " The staff will help."),
            ("hud_text.0001", "Fresh produce"),
            ("hud_text.0002", "Half price"),
            ("chat.0011", "Town square greeting"),
            ("chat.0012", "The market is ready."),
            ("menu_label.0001", "Buy ticket"),
            ("menu_label.0002", "Enter market"),
            ("menu_label.0003", "Market of Stars"),
            ("menu_title.0001", "Night Market"),
        ])
    );
    assert!(
        dynamic_candidates(SERVER, source.as_bytes())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn dynamic_notes_are_source_ordered_private_and_do_not_split_compositions() {
    let source = concat!(
        "PlayerEvents.chat(event => {\n",
        "  const player = event.player\n",
        "  player.tell(Text.of('Your balance: ').append(secretPrice()))\n",
        "  player.tell(`Balance: ${hiddenPrice}`)\n",
        "  player.tell('Balance: ' + hiddenPrice)\n",
        "  player.setStatusMessage(pickOffer())\n",
        "  player.tell(Text.translate(secretKey))\n",
        "  player.tell('Welcome to the market!')\n",
        "})\n",
        "ItemEvents.tooltip(receipt => {\n",
        "  receipt.add('moru:receipt', ['Valid until noon.', makeFooter(privateInfo)])\n",
        "  unrelated.render(`Never inspect ${Item.of('moru:coin').withName('Inner code')}`)\n",
        "  unrelated.add('moru:receipt', makeFooter(privateInfo))\n",
        "})\n",
    );
    let (actual, review) = scan(CLIENT, source.as_bytes()).unwrap();
    assert_eq!(
        actual,
        entries([
            ("chat.0001", "Welcome to the market!"),
            ("tooltip.0001", "Valid until noon."),
        ])
    );
    assert_eq!(
        review,
        [
            "line 3: chat — unrecognized text function",
            "line 4: chat — interpolated template",
            "line 5: chat — computed expression",
            "line 6: status — unrecognized text function",
            "line 11: tooltip — unrecognized text function",
        ]
    );
    let rewritten = apply(
        CLIENT,
        source.as_bytes(),
        &entries([
            ("chat.0001", "시장에 오신 걸 환영해요!"),
            ("tooltip.0001", "정오까지 사용할 수 있어요."),
        ]),
    )
    .unwrap();
    assert_eq!(
        rewritten,
        source
            .replace("Welcome to the market!", "시장에 오신 걸 환영해요!")
            .replace("Valid until noon.", "정오까지 사용할 수 있어요.")
            .as_bytes()
    );
}

#[test]
fn ignores_matching_methods_on_shadowed_or_unproven_receivers() {
    let source = r#"
const other = {};
other.displayName('Library label')
event.create('local').displayName('Unbound event')
other.player.tell('Private recipient')
other.set('Label key', 'Internal value')
other.add('Label key', 'Internal value')
ItemEvents.tooltip(event => {
  const registry = new Map()
  registry.set('moru:token', 'Metadata is not text')
  event.unrelated.add('moru:token', 'Unrelated property')
  {
    const event = other
    event.add('moru:token', 'Shadowed object')
  }
  function unrelated(event) {
    event.add('moru:token', 'Shadowed parameter')
  }
  event.add('moru:token', 'A valid hint')
})
ItemEvents.tooltip(event => {
  event = other
  event.add('moru:token', 'Reassigned parameter')
})
{
  const ItemEvents = other
  ItemEvents.tooltip(event => event.add('moru:token', 'Shadowed API'))
}
const notForDisplay = Text.literal('Unused component')
PlayerEvents.chat(event => {
  {
    const Text = other
    event.player.tell(Text.literal('Not a known component call'))
  }
})
"#;
    let (actual, review) = scan(SERVER, source.as_bytes()).unwrap();
    assert_eq!(actual, entries([("tooltip.0001", "A valid hint")]));
    assert_eq!(review, ["line 33: chat — unrecognized text function"]);
}

#[test]
fn translates_modern_item_name_and_lore_not_other_component_data() {
    let source = r#"
ItemEvents.rightClicked('moru:seal', e => {
  const held = e.player.getMainHandItem()
  held.set('minecraft:custom_name', Text.of('Sealed Permit'))
  held.set('minecraft:lore', ['Only 2.50 coins.', Text.gold('For daytime visits.')])
  held.set('moru:internal_key', 'Private configuration')
  held.customName = 'Town Pass'
  e.player.give(Item.of('moru:seal').withCustomName('Stamped Seal').withLore(['Not transferable.']))
  const other = new Map()
  other.set('minecraft:custom_name', 'Internal map value')
})
"#;
    assert_eq!(
        extract(SERVER, source.as_bytes()).unwrap(),
        entries([
            ("item_name.0001", "Sealed Permit"),
            ("tooltip.0001", "Only 2.50 coins."),
            ("tooltip.0002", "For daytime visits."),
            ("item_name.0002", "Town Pass"),
            ("item_name.0003", "Stamped Seal"),
            ("tooltip.0003", "Not transferable."),
        ])
    );
}

#[test]
fn leaves_nested_setters_opaque_inside_manual_arguments() {
    let source = concat!(
        "PlayerEvents.loggedIn(e => {\n",
        "  e.player.tell(priceLabel(Item.of('moru:seal').withName('Not a separate slot')))\n",
        "  e.player.tell('Welcome!')\n",
        "})\n",
    );
    let (actual, review) = scan(SERVER, source.as_bytes()).unwrap();
    assert_eq!(actual, entries([("chat.0001", "Welcome!")]));
    assert_eq!(review, ["line 2: chat — unrecognized text function"]);
}

#[test]
fn only_edits_visible_fields_on_known_registry_builders() {
    let source = r#"
StartupEvents.registry('block', e => {
  e.create('market_pillar').tagBlock('moru:decor').formattedDisplayName().displayName('Market Pillar')
})
StartupEvents.registry('fluid', e => {
  e.create('market_dye').tint(0xFEDCBA).formattedDisplayName(Text.gold('Market Dye'))
})
onEvent('block.registry', e => {
  e.create('stall', 'slab').material('wood').hardness(2).box(0, 0, 0, 16, 8, 16, true).displayName('Market Stall')
  e.create('counter').displayName('Market Counter')
  e.create('safe').material('metal').build().displayName('Not the builder any more')
})
StartupEvents.registry('item', e => {
  e.create('market_permit').tooltip('Shop opens at 12:00.').translationKey('moru.internal.key')
})
"#;
    assert_eq!(
        extract(JS, source.as_bytes()).unwrap(),
        entries([
            ("display_name.0001", "Market Pillar"),
            ("display_name_component.0001", "Market Dye"),
            ("display_name_component.0002", "Market Stall"),
            ("display_name.0002", "Market Counter"),
            ("tooltip.0001", "Shop opens at 12:00."),
        ])
    );
}
