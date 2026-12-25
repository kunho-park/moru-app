package sample;

import net.minecraftforge.common.ForgeConfigSpec;

public class Settings {
    Settings(ForgeConfigSpec.Builder builder) {
        builder.comment("How fast trains go").define("train speed", 5);
    }
}
