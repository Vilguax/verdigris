import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.game.ServerboundInteractPacket;
import net.minecraft.server.Bootstrap;

public class InteractProbe {
    static String verdict(String bytes) {
        ByteBuf buffer = Unpooled.wrappedBuffer(HexFormat.of().parseHex(bytes));
        try {
            ServerboundInteractPacket packet = ServerboundInteractPacket.STREAM_CODEC.decode(new FriendlyByteBuf(buffer));
            if (buffer.isReadable()) return "trop long";
            String where = packet.location().x + " " + packet.location().y + " " + packet.location().z;
            return packet.entityId() + " " + packet.hand().ordinal() + " " + where + " " + packet.usingSecondaryAction();
        } catch (IndexOutOfBoundsException error) {
            return "trop court";
        } catch (RuntimeException error) {
            return "refus";
        }
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        List<String> out = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            String bytes = line.split(" ")[0];
            out.add(bytes + " " + verdict(bytes));
        }
        Files.writeString(Path.of(args[0]), String.join("\n", out) + "\n");
    }
}
