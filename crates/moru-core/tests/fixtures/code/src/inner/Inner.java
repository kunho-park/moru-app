package inner;

import net.minecraft.network.chat.Component;

/** Of a mod in the jar of another. */
public class Inner {
    Component text() {
        return Component.literal("Said by the inner mod");
    }
}
