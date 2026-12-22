/* struct sockaddr_ll (Linux): сокетов AF_PACKET у FossAi нет, тип нужен
 * разбору адресов интерфейсов в System.Native. */
#ifndef FOSSAI_COMPAT_LINUX_IF_PACKET_H
#define FOSSAI_COMPAT_LINUX_IF_PACKET_H
struct sockaddr_ll {
    unsigned short sll_family;
    unsigned short sll_protocol;
    int sll_ifindex;
    unsigned short sll_hatype;
    unsigned char sll_pkttype;
    unsigned char sll_halen;
    unsigned char sll_addr[8];
};
#endif
