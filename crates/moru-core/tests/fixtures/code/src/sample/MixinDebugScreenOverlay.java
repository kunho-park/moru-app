package sample;

import java.util.List;
import net.minecraft.client.gui.components.DebugScreenOverlay;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

@Mixin(DebugScreenOverlay.class)
abstract class MixinDebugScreenOverlay {
    private int sections;

    private void addLines(CallbackInfoReturnable<List<String>> info) {
        info.getReturnValue().add("Sections drawn: " + sections);
    }
}
