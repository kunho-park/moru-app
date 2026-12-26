package sample;

import net.minecraft.network.chat.Component;

/** Names the mod writes its language file from, and one text that is in that file only by chance. */
class Gems {
    private static final String[] NAMES = {
        "Gem one", "Gem two", "Gem three", "Gem four", "Gem five", "Gem six", "Gem seven", "Gem eight",
        "Gem nine", "Gem twenty one", "Gem twenty two", "Gem twenty three", "Gem twenty four",
        "Gem twenty five", "Gem twenty six", "Gem twenty seven", "Gem twenty eight", "Gem twenty nine",
        "Gem thirty one", "Gem thirty two", "Gem thirty three", "Gem thirty four", "Gem thirty five",
        "Gem thirty six", "Gem thirty seven", "Gem thirty eight", "Gem thirty nine", "Gem forty one",
        "Gem forty two", "Gem forty three", "Gem forty four", "Gem forty five", "Gem forty six",
        "Gem forty seven", "Gem forty eight", "Gem forty nine", "Gem fifty one", "Gem fifty two",
        "Gem fifty three", "Gem fifty four", "Gem fifty five", "Gem fifty six", "Gem fifty seven",
        "Gem fifty eight", "Gem fifty nine", "Gem sixty one", "Gem sixty two", "Gem sixty three",
        "Gem sixty four", "Gem sixty five", "Gem sixty six", "Gem sixty seven", "Gem sixty eight",
        "Gem sixty nine",
    };

    Component name(int gem) {
        return Component.literal(NAMES[gem]);
    }

    Component broken() {
        return Component.literal("The gem is broken");
    }
}
