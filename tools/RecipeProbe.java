import com.google.gson.JsonParser;
import com.mojang.serialization.JsonOps;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.resources.FileToIdConverter;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.crafting.CraftingInput;
import net.minecraft.world.item.crafting.CraftingRecipe;
import net.minecraft.world.item.crafting.Recipe;

public class RecipeProbe {
    static String hex(ItemStack stack, RegistryAccess registries) {
        ByteBuf buffer = Unpooled.buffer();
        ItemStack.OPTIONAL_STREAM_CODEC.encode(new RegistryFriendlyByteBuf(buffer, registries), stack);
        return ByteBufUtil.hexDump(buffer);
    }

    static String craft(Map<String, CraftingRecipe> recipes, CraftingInput input, RegistryAccess registries) {
        for (Map.Entry<String, CraftingRecipe> entry : recipes.entrySet()) {
            if (!entry.getValue().matches(input, null)) {
                continue;
            }
            StringBuilder out = new StringBuilder(entry.getKey());
            out.append(' ').append(hex(entry.getValue().assemble(input), registries)).append(' ');
            for (ItemStack rest : entry.getValue().getRemainingItems(input)) {
                out.append(hex(rest, registries));
            }
            return out.toString();
        }
        return "-";
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        MultiPackResourceManager resources = new MultiPackResourceManager(
            PackType.SERVER_DATA, List.of(ServerPacksSource.createVanillaPackSource().fullResources()));
        LayeredRegistryAccess<RegistryLayer> layers = RegistryLayer.createRegistryAccess();
        RegistryAccess.Frozen builtIn = layers.getLayer(RegistryLayer.STATIC);
        List<Registry.PendingTags<?>> tags = TagLoader.loadTagsForExistingRegistries(resources, builtIn);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(builtIn, tags);
        RegistryAccess.Frozen world = RegistryDataLoader.load(
            resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool()).get();
        tags.forEach(Registry.PendingTags::apply);
        RegistryAccess.Frozen registries = layers.replaceFrom(RegistryLayer.WORLD, world).compositeAccess();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(registries).forEach(pending -> pending.apply());
        Map<String, CraftingRecipe> recipes = new TreeMap<>();
        FileToIdConverter files = FileToIdConverter.json("recipe");
        for (var entry : files.listMatchingResources(resources).entrySet()) {
            Recipe<?> recipe = Recipe.DIRECT_CODEC.parse(
                registries.createSerializationContext(JsonOps.INSTANCE),
                JsonParser.parseReader(entry.getValue().openAsReader())).getOrThrow();
            String id = files.fileToId(entry.getKey()).toString();
            if (recipe instanceof CraftingRecipe crafting && !id.equals("minecraft:map_extending")) {
                recipes.put(id, crafting);
            }
        }
        List<String> out = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            RegistryFriendlyByteBuf buffer = new RegistryFriendlyByteBuf(
                Unpooled.wrappedBuffer(HexFormat.of().parseHex(line.split(" ")[0])), registries);
            List<ItemStack> grid = new ArrayList<>();
            StringBuilder cells = new StringBuilder();
            for (int cell = 0; cell < 9; cell++) {
                grid.add(ItemStack.OPTIONAL_STREAM_CODEC.decode(buffer));
                cells.append(hex(grid.get(cell), registries));
            }
            out.add(cells + " " + craft(recipes, CraftingInput.of(3, 3, grid), registries));
        }
        Files.writeString(Path.of(args[1]), String.join("\n", out) + "\n");
    }
}
