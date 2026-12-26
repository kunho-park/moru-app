package sample;

import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;
import java.util.function.Supplier;
import net.minecraft.ChatFormatting;
import net.minecraft.client.gui.Font;
import net.minecraft.client.gui.GuiGraphics;
import net.minecraft.network.chat.Component;

/** Texts that go a longer way to the screen. */
public class Ways {
    private static final Map<String, String> LABELS = new HashMap<>();

    static {
        register("axis", "Turn around the axis");
        register("facing", "Look the other way");
    }

    private final Function<String, Component> maker = Component::literal;

    private static void register(String name, String label) {
        LABELS.put(name, label);
    }

    Component aSentenceForEachChoice(boolean open, float least) {
        return Component.literal((open ? "Greater than " : "From ") + least);
    }

    Component noSentence(boolean open) {
        return Component.literal(ChatFormatting.GREEN + (open ? "Has room" : "Is full"));
    }

    Component throughAMap(String name) {
        return Component.literal(LABELS.getOrDefault(name, "No label"));
    }

    void intoSomebodysList(List<Component> lines, boolean active) {
        lines.add(Component.literal(active ? "Is active" : "Is not active").copy());
    }

    void overTwoLines(List<Component> lines) {
        lines.add(Component.literal("Turns what it is given"));
        lines.add(Component.literal("into something better"));
    }

    void outOfAnArray(GuiGraphics graphics, Font font) {
        String[] lines = {"First line", "Second line"};
        for (int i = 0; i < lines.length; i++) {
            graphics.drawString(font, lines[i], 0, i * 9, -1);
        }
    }

    Component throughBranches(int mode) {
        String who;
        try {
            switch (mode) {
                case 0:
                    who = "Nobody";
                    break;
                case 1:
                    who = "Only friends";
                    break;
                default:
                    who = Integer.toString(10 / mode);
            }
        } catch (ArithmeticException e) {
            who = "Everybody but you";
        }
        return Component.literal(who);
    }

    Supplier<Component> throughALambda(int count) {
        return () -> Component.literal("Said later, " + count + " times");
    }

    Component throughAFunction() {
        return maker.apply("Given to a function");
    }

    List<Component> throughAStream() {
        return List.of("Out of a stream").stream().map(text -> (Component) Component.literal(text)).toList();
    }

    Component inParts(int count) {
        return Component.literal("You have ").append(String.valueOf(count)).append(" new messages");
    }

    Component throughABuilder(boolean more) {
        StringBuilder text = new StringBuilder("There is one");
        if (more) {
            text.append(", and there are more");
        }
        return Component.literal(text.toString());
    }

    Component written() {
        return Component.literal("{\"text\":\"Not read as JSON here\"}");
    }

    /** A long takes two places among a class's constants, and the emoji is written in a way of Java's own. */
    Component strange(long since) {
        return Component.literal(since > 1_600_000_000_000L ? "New record \uD83C\uDF89" : "Nothing new");
    }
}
