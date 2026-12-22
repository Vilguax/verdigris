import com.mojang.serialization.DynamicOps;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponentType;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.nbt.Tag;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;

public class ComponentNbtProbe {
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
    static String describe(int id, String input, RegistryAccess registries, DynamicOps<Tag> ops) throws Exception {
        DataComponentType type = BuiltInRegistries.DATA_COMPONENT_TYPE.byId(id);
        if (type.codec() == null) {
            return "- -";
        }
        ByteBuf buffer = Unpooled.wrappedBuffer(HexFormat.of().parseHex(input));
        Object value = type.streamCodec().decode(new RegistryFriendlyByteBuf(buffer, registries));
        Tag tag = (Tag) type.codec().encodeStart(ops, value).getOrThrow();
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        NbtIo.writeAnyTag(tag, new DataOutputStream(bytes));
        String stored = HexFormat.of().formatHex(bytes.toByteArray());
        var parsed = type.codec().parse(ops, tag);
        if (!parsed.isSuccess()) {
            return stored + " !";
        }
        ByteBuf back = Unpooled.buffer();
        type.streamCodec().encode(new RegistryFriendlyByteBuf(back, registries), parsed.getOrThrow());
        return stored + " " + HexFormat.of().formatHex(ByteBufUtil.getBytes(back));
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        RegistryAccess registries = registries();
        DynamicOps<Tag> ops = registries.createSerializationContext(NbtOps.INSTANCE);
        Set<String> out = new LinkedHashSet<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            String[] fields = line.split(" ", -1);
            if (fields[1].equals("y")) {
                int id = Integer.parseInt(fields[0]);
                String input = fields[3].substring(0, 2 * Integer.parseInt(fields[2]));
                out.add(id + " " + input + " " + describe(id, input, registries, ops));
            }
        }
        Files.writeString(Path.of(args[1]), String.join("\n", out) + "\n");
    }
}
