package net.minecraft.network.chat;

public class MutableComponent implements Component {
    public MutableComponent append(String text) {
        return this;
    }

    public MutableComponent copy() {
        return this;
    }
}
