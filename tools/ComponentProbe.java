import com.mojang.serialization.DynamicOps;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponentType;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;

public class ComponentProbe {
    static RegistryAccess.Frozen registries() throws Exception {
        MultiPackResourceManager resources = new MultiPackResourceManager(
            PackType.SERVER_DATA, List.of(ServerPacksSource.createVanillaPackSource().fullResources()));
        LayeredRegistryAccess<RegistryLayer> layers = RegistryLayer.createRegistryAccess();
        RegistryAccess.Frozen builtIn = layers.getLayer(RegistryLayer.STATIC);
        List<Registry.PendingTags<?>> tags = TagLoader.loadTagsForExistingRegistries(resources, builtIn);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(builtIn, tags);
        RegistryAccess.Frozen world = RegistryDataLoader.load(
            resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool()).get();
        tags.forEach(Registry.PendingTags::apply);
        return layers.replaceFrom(RegistryLayer.WORLD, world).compositeAccess();
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    static String verdict(DataComponentType type, byte[] bytes, RegistryAccess registries, DynamicOps ops) {
        ByteBuf buffer = Unpooled.wrappedBuffer(bytes);
        Object value;
        try {
            value = type.streamCodec().decode(new RegistryFriendlyByteBuf(buffer, registries));
        } catch (Throwable error) {
            return String.valueOf(error).contains("Failed to decode") ? "s 0" : "n 0";
        }
        try {
            boolean stored = type.codec() == null || type.codec().encodeStart(ops, value).isSuccess();
            return stored ? "y " + buffer.readerIndex() : "n 0";
        } catch (Throwable error) {
            return "n 0";
        }
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        RegistryAccess registries = registries();
        DynamicOps<?> ops = registries.createSerializationContext(NbtOps.INSTANCE);
        List<String> out = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            String[] fields = line.split(" ", -1);
            DataComponentType<?> type = BuiltInRegistries.DATA_COMPONENT_TYPE.byId(Integer.parseInt(fields[0]));
            String verdict = verdict(type, HexFormat.of().parseHex(fields[3]), registries, ops);
            if (fields[1].equals("r") && verdict.startsWith("y")) {
                verdict = "r 0";
            }
            out.add(fields[0] + " " + verdict + " " + fields[3]);
        }
        Files.writeString(Path.of(args[1]), String.join("\n", out) + "\n");
    }
}
