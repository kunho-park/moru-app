package sample;

import net.minecraft.network.chat.Component;

/** Called a test, but the mod runs it whenever somebody joins a world. */
class StartTest {
    static Component warning() {
        return Component.literal("Two mods change the same recipe");
    }
}
