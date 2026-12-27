# bead: a cpanfile.snapshot that's a symlink (one snapshot shared by several checkouts) is
# written through the link, as Carton and Carmel write it. The link was replaced by a
# regular file, and the file it named kept the old snapshot.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
my $web = Bead::Test::Web->new;
$web->release('Bead-Test-LinkOne', '1.0');
$web->release('Bead-Test-LinkTwo', '1.0');
local $ENV{BEAD_NO_AUDIT} = 1;

for my $tool ('install', 'carton install') {
    my @cmd = ($bead, split ' ', $tool);
    subtest "bead $tool" => sub {
        my $app = cli(clean => 1);
        my $mirror = $web->mirror;
        local $ENV{PERL_CARTON_MIRROR} = $mirror;
        $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::LinkOne';\n");
        $app->cmd_ok(@cmd);

        my $link = $app->dir->child('cpanfile.snapshot');
        my $shared = $app->dir->child('shared/cpanfile.snapshot');
        $shared->parent->mkpath;
        rename $link, $shared or die $!;
        symlink 'shared/cpanfile.snapshot', $link or die $!;

        $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::LinkOne';\nrequires 'Bead::Test::LinkTwo';\n");
        $app->cmd_ok(@cmd);
        ok -l $link, "cpanfile.snapshot is still a symlink";
        like $shared->slurp, qr/^  Bead-Test-LinkTwo-1\.0$/m, "and the file it names has the new dist";
    };
}

done_testing;
