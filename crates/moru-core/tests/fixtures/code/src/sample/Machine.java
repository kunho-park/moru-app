package sample;

import mcjty.lib.builder.TooltipBuilder;
import mcjty.lib.gui.widgets.Button;
import mcjty.lib.gui.widgets.ChoiceLabel;

/** Made with McJtyLib, which shows what it is given. The screen itself is in machine.gui. */
public class Machine {
    final Button apply = new Button().text("Apply").channel("Hidden channel")
            .tooltips("Send the recipe", "to the machine");
    final Object info = TooltipBuilder.parameter("mode of it", machine -> "Mode whitelist");

    ChoiceLabel redstone(int ticks) {
        return new ChoiceLabel().choices("Ignored", "Pulse")
                .choiceTooltip("Ignored", "Redstone mode:", "Ignored")
                .choiceTooltip("Pulse", "Loop the cycle", "all the time.", "Wait " + ticks + " ticks");
    }
}
