# caravan: a cpanfile.snapshot that's a symlink (one snapshot shared by several checkouts) is
# written through the link, as Carton and Carmel write it. The link was replaced by a
# regular file, and the file it named kept the old snapshot.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $caravan = Caravan::Test::caravan_bin();
my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-LinkOne', '1.0');
$web->release('Caravan-Test-LinkTwo', '1.0');
local $ENV{CARAVAN_NO_AUDIT} = 1;

for my $tool ('install', 'install --local') {
    my @cmd = ($caravan, split ' ', $tool);
    subtest "caravan $tool" => sub {
        my $app = cli(clean => 1);
        my $mirror = $web->mirror;
        $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::LinkOne';\n");
        $app->cmd_ok(@cmd);

        my $link = $app->dir->child('cpanfile.snapshot');
        my $shared = $app->dir->child('shared/cpanfile.snapshot');
        $shared->parent->mkpath;
        rename $link, $shared or die $!;
        symlink 'shared/cpanfile.snapshot', $link or die $!;

        $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::LinkOne';\nrequires 'Caravan::Test::LinkTwo';\n");
        $app->cmd_ok(@cmd);
        ok -l $link, "cpanfile.snapshot is still a symlink";
        like $shared->slurp, qr/^  Caravan-Test-LinkTwo-1\.0$/m, "and the file it names has the new dist";
    };
}

done_testing;
