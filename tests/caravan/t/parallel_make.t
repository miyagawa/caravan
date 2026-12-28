# caravan: an XS build alone at a small -j gets make -jN from the free build slots and must
# not wait for a slot it already took (it hung: all the slots went to -jN, none left for
# the step itself)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

for my $j (2, 3) {
    my $app = cli(clean => 1);
    $app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "120", $caravan, "cpm", "install", "-w", $j, "-L", "lib", "Clone");
    is $app->exit_code, 0, "-j$j: Clone builds (killed by SIGALRM means it hung)";
    $app->cmd_ok("perl", "-Ilib/lib/perl5", "-MClone", "-e", "1");
}

done_testing;
