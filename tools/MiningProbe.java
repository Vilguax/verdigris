import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

public class MiningProbe {
    static final long FNV_OFFSET = 0xcbf29ce484222325L;
    static final long FNV_PRIME = 0x100000001b3L;

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository packs = ServerPacksSource.createVanillaTrustedRepository();
        packs.reload();
        packs.setSelected(List.of("vanilla"));
        MultiPackResourceManager resources = new MultiPackResourceManager(PackType.SERVER_DATA, packs.openAllSelected());
        TagLoader.loadTagsForExistingRegistries(resources, RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY))
                .forEach(p -> p.apply());
        HolderLookup.Provider world = VanillaRegistries.createWorldLookup();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(world).forEach(p -> p.apply());
        Path folder = Path.of(args[0]);
        try (PrintWriter out = open(folder.resolve("outils.tsv"))) {
            tools(out);
        }
    }

    static PrintWriter open(Path path) throws Exception {
        return new PrintWriter(Files.newBufferedWriter(path, StandardCharsets.UTF_8));
    }

    static void tools(PrintWriter out) {
        List<ItemStack> stacks = new ArrayList<>();
        stacks.add(ItemStack.EMPTY);
        for (Item item : BuiltInRegistries.ITEM) {
            if (item.getDefaultInstance().has(DataComponents.TOOL)) stacks.add(new ItemStack(item));
        }
        for (ItemStack stack : stacks) {
            long hash = FNV_OFFSET;
            for (BlockState state : Block.BLOCK_STATE_REGISTRY) {
                int bits = Float.floatToIntBits(stack.getDestroySpeed(state));
                boolean correct = !state.requiresCorrectToolForDrops() || stack.isCorrectToolForDrops(state);
                for (int k = 0; k < 4; k++) hash = (hash ^ ((bits >>> (8 * k)) & 0xff)) * FNV_PRIME;
                hash = (hash ^ (correct ? 1 : 0)) * FNV_PRIME;
            }
            Item item = stack.isEmpty() ? Items.AIR : stack.getItem();
            out.print(BuiltInRegistries.ITEM.getKey(item) + "\t" + String.format("%016x", hash) + "\n");
        }
    }
}
