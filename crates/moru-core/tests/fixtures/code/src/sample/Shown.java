package sample;

import net.minecraft.client.gui.Font;
import net.minecraft.client.gui.GuiGraphics;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.ResourceLocation;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** Texts that are shown right where they are written, among others that nobody sees. */
public class Shown {
    private static final Logger LOG = LoggerFactory.getLogger("Sample Mod");
    private String state = "Not connected";

    Component plain() {
        return Component.literal("Only Minecarts can be coupled");
    }

    void joined(GuiGraphics graphics, Font font, int speed) {
        graphics.drawString(font, "Speed: " + speed + "% RPM", 0, 0, -1);
    }

    void formatted(GuiGraphics graphics, Font font, double value) {
        graphics.drawString(font, String.format("Set %s to %.1f%%", name(), value), 0, 9, -1);
    }

    String name() {
        return "the speed limit";
    }

    void connect() {
        state = "Connected";
    }

    Component state() {
        return Component.literal(state);
    }

    Component whenSomebodyJoins() {
        return StartTest.warning();
    }

    Component withALine() {
        return Component.translatable("sample.title");
    }

    Component withoutALine() {
        return Component.translatable("Nobody wrote a line for this");
    }

    boolean compares(String mode) {
        return mode.equals("Creative only");
    }

    void logs(int count) {
        LOG.info("Loaded {} things", count);
    }

    void fails() {
        throw new IllegalStateException("Only in the log");
    }

    ResourceLocation id() {
        return new ResourceLocation("sample", "textures/gui/the panel.png");
    }
}
