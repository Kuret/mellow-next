#pragma once

#ifdef USE_VULKAN_DMABUF_IMAGES
#    include <LibGfx/VulkanImage.h>
#    include <sys/socket.h>
#endif

namespace {

#ifdef USE_VULKAN_DMABUF_IMAGES
// A displayed backing store goes back to Ladybird as soon as the view
// moves to a later frame. The shell can hold a texture for much longer.
// Finish copying the visible rectangle into independent memory here.
bool copy_frame(Gfx::VulkanContext const& gpu, VkImage source, Gfx::VulkanImage const& output)
{
    auto commands = gpu.command_buffer;
    VkCommandBufferBeginInfo begin {};
    begin.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
    begin.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (vkResetCommandBuffer(commands, 0) != VK_SUCCESS || vkBeginCommandBuffer(commands, &begin) != VK_SUCCESS)
        return false;

    // The pinned Linux compositor hands over completed images in GENERAL.
    // Keep that layout on both sides of each ownership transfer.
    VkImageMemoryBarrier barriers[2] {};
    for (auto& barrier : barriers) {
        barrier.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
        barrier.oldLayout = barrier.newLayout = VK_IMAGE_LAYOUT_GENERAL;
        barrier.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 };
    }
    auto& from = barriers[0];
    from.image = source;
    from.srcQueueFamilyIndex = VK_QUEUE_FAMILY_EXTERNAL;
    from.dstQueueFamilyIndex = gpu.graphics_queue_family;
    from.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
    auto& to = barriers[1];
    to.image = output.image;
    to.srcQueueFamilyIndex = to.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    to.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, nullptr, 0, nullptr, 2, barriers);

    VkImageCopy region {};
    region.srcSubresource = region.dstSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 };
    region.extent = output.info.extent;
    vkCmdCopyImage(commands, source, VK_IMAGE_LAYOUT_GENERAL, output.image, VK_IMAGE_LAYOUT_GENERAL, 1, &region);
    for (auto& barrier : barriers) {
        barrier.srcAccessMask = barrier.dstAccessMask;
        barrier.dstAccessMask = 0;
        barrier.srcQueueFamilyIndex = gpu.graphics_queue_family;
        barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_EXTERNAL;
    }
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, nullptr, 0, nullptr, 2, barriers);
    if (vkEndCommandBuffer(commands) != VK_SUCCESS)
        return false;
    VkSubmitInfo submit {};
    submit.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO;
    submit.commandBufferCount = 1;
    submit.pCommandBuffers = &commands;
    return vkQueueSubmit(gpu.graphics_queue, 1, &submit, VK_NULL_HANDLE) == VK_SUCCESS
        && vkQueueWaitIdle(gpu.graphics_queue) == VK_SUCCESS;
}

RefPtr<Gfx::VulkanImage> snapshot(Gfx::VulkanContext const& gpu, Gfx::LinuxDmaBufHandle const& image, Gfx::IntSize size)
{
    if (image.drm_format != DRM_FORMAT_ARGB8888 || image.modifier != DRM_FORMAT_MOD_LINEAR
        || image.size.width() < size.width() || image.size.height() < size.height())
        return {};
    constexpr auto format = VK_FORMAT_B8G8R8A8_UNORM;
    auto device = gpu.logical_device;
    auto source = Gfx::import_linux_dmabuf_image(gpu.physical_device, device, gpu.ext_procs.get_memory_fd_properties, image, format, VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    if (source.is_error())
        return {};
    ScopeGuard release = [&] {
        vkDestroyImage(device, source.value().image, nullptr);
        vkFreeMemory(device, source.value().memory, nullptr);
    };
    uint64_t modifiers[] = { DRM_FORMAT_MOD_LINEAR };
    auto target = Gfx::create_shared_vulkan_image(gpu, size.width(), size.height(), format, modifiers);
    if (target.is_error())
        return {};
    auto copy = target.release_value();
    if (copy->info.modifier != DRM_FORMAT_MOD_LINEAR || copy->info.row_pitch > 65536
        || !copy_frame(gpu, source.value().image, *copy))
        return {};
    return copy;
}

// Match mellow_surface::graphics::DmaBuffer. A single descriptor travels
// on the reverse side of the command socket before its stdout marker.
bool send_frame(int socket, int fd, u32 id, Gfx::VulkanImage const& image, FILE* stream)
{
    auto const& info = image.info;
    u32 packet[] = { id, info.extent.width, info.extent.height, DRM_FORMAT_ARGB8888, static_cast<u32>(info.row_pitch), 0, 0, 0 };
    iovec iov { packet, sizeof(packet) };
    alignas(cmsghdr) u8 control[CMSG_SPACE(sizeof(int))] {};
    msghdr message {};
    message.msg_iov = &iov;
    message.msg_iovlen = 1;
    message.msg_control = control;
    message.msg_controllen = sizeof(control);
    auto* entry = CMSG_FIRSTHDR(&message);
    entry->cmsg_level = SOL_SOCKET;
    entry->cmsg_type = SCM_RIGHTS;
    entry->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(entry), &fd, sizeof(fd));
    ssize_t sent;
    do {
        sent = sendmsg(socket, &message, MSG_NOSIGNAL);
    } while (sent < 0 && errno == EINTR);
    return sent == sizeof(packet) && fwrite(&id, sizeof(id), 1, stream) == 1
        && fwrite("MLD1", 1, 4, stream) == 4 && fflush(stream) == 0;
}
#endif

class FramePublisher {
    AK_MAKE_NONCOPYABLE(FramePublisher);
    AK_MAKE_NONMOVABLE(FramePublisher);

public:
    explicit FramePublisher(int input)
        : m_socket(input)
    {
#ifdef USE_VULKAN_DMABUF_IMAGES
        m_enabled = Core::Environment::get("MELLOW_DMABUF"sv) == "2"sv;
#endif
    }

    ~FramePublisher()
    {
#ifdef USE_VULKAN_DMABUF_IMAGES
        if (m_gpu.has_value()) {
            vkDestroyCommandPool(m_gpu->logical_device, m_gpu->command_pool, nullptr);
            vkDestroyDevice(m_gpu->logical_device, nullptr);
            vkDestroyInstance(m_gpu->instance, nullptr);
        }
#endif
    }

    bool uses_textures() const { return m_enabled; }

    bool present(WebView::HeadlessWebView& page, FILE* stream, u32 id)
    {
#ifdef USE_VULKAN_DMABUF_IMAGES
        auto frame = page.backing_stores().displayed_frame();
        if (!frame.has_value() || !frame->shared_image_buffer || frame->device_pixel_ratio != page.device_pixel_ratio())
            return true;
        if (auto* image = frame->shared_image_buffer->linux_dmabuf_handle()) {
            auto size = frame->size;
            if (size.width() < 160 || size.width() > 4096 || size.height() < 120 || size.height() > 2560)
                return false;
            if (m_enabled && !m_gpu.has_value()) {
                auto context = Gfx::create_vulkan_context();
                if (!context.is_error())
                    m_gpu = context.release_value();
            }
            if (m_enabled && m_gpu.has_value()) {
                if (auto copy = snapshot(*m_gpu, *image, size)) {
                    int fd = copy->get_dma_buf_fd();
                    if (fd >= 0) {
                        ScopeGuard close_fd = [&] { ::close(fd); };
                        return send_frame(m_socket, fd, id, *copy, stream);
                    }
                }
            }
            // Invalidate GPU stores and wait for a fresh CPU frame.
            // Never read a tiled image or retry after a partial packet.
            m_enabled = false;
            page.set_presents_from_cpu_memory(true);
            return true;
        }
#endif
        return paint(page, stream, id);
    }

private:
    [[maybe_unused]] int m_socket;
    bool m_enabled { false };
#ifdef USE_VULKAN_DMABUF_IMAGES
    Optional<Gfx::VulkanContext> m_gpu;
#endif
};

}
