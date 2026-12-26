package sample;

import net.minecraft.client.gui.Font;
import net.minecraft.client.gui.GuiGraphics;

/** For Java 8, which joins texts with a StringBuilder. */
public class Old {
    void joined(GuiGraphics graphics, Font font, int count) {
        graphics.drawString(font, "Removed " + count + " couplings", 0, 0, -1);
    }
}
