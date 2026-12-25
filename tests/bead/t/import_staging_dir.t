# bead: a staging copy that an interrupted import left in the artifact repository
# (`<AUTHOR>/.<Dist-Version>.tmp-<pid>`, blib/meta and all) isn't an artifact: it's not
# listed, and an install doesn't pick it or record its name in the snapshot.
use strict;
use Test::More;
use File::Find ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->cmd_ok($bead, "install");

my $art;
File::Find::find(sub { $art = $File::Find::name if $_ eq 'Try-Tiny-0.31' && -d "$_/blib/meta" }, $app->dir->child('.state/bead-home/builds')->stringify);
ok $art, "the artifact is in the artifact repository" or BAIL_OUT("no artifact");
(my $staging = $art) =~ s{/Try-Tiny-0\.31\z}{/.Try-Tiny-0.31.tmp-12345};
system("cp", "-Rp", $art, $staging) == 0 or die;
system("rm", "-rf", $art) == 0 or die;

# carmel find lists the artifact repository's artifacts of a module
$app->run("find", "Try::Tiny");
is $app->exit_code, 0, "carmel find runs";
unlike $app->stdout, qr/\.tmp-12345/, "find doesn't list the staging copy" or diag $app->stdout;

# the artifact is gone: the install builds it again, rather than taking the staging copy
$app->dir->child('cpanfile.snapshot')->remove;
$app->cmd_ok($bead, "install");
unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/\.tmp-12345/, "the snapshot doesn't name it";
ok -d "$art/blib/meta", "the artifact was built again";
$app->cmd_ok($bead, "exec", "perl", "-MTry::Tiny", "-e", 'print $INC{"Try/Tiny.pm"}');
unlike $app->stdout, qr/\.tmp-12345/, "\@INC has the artifact, not the staging copy";

done_testing;
