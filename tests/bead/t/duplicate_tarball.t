# bead: one local tarball given twice in a run (as a path and as a file: url, or in two
# cpanfile `url` entries) is built once (PER-192). It was configured twice at the same
# moment, in the same work directory, and both failed.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Bead-Test-Twice-1');
$build->child('lib/Bead/Test/Twice')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Twice", VERSION_FROM => "lib/Bead/Test/Twice.pm");\n});
$build->child('lib/Bead/Test/Twice.pm')->spew(qq{package Bead::Test::Twice;\nour \$VERSION = "1";\n1;\n});
$build->child('lib/Bead/Test/Twice/Other.pm')->spew(qq{package Bead::Test::Twice::Other;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-Twice-1.tar.gz'), "Bead-Test-Twice-1") == 0 or die;
my $url = "file://" . $dir->child('Bead-Test-Twice-1.tar.gz');

for my $tool (qw(cpm cpanm)) {
    my @cmd = $tool eq 'cpm' ? ($bead, 'cpm', 'install', '-L', "$tool-lib") : ($bead, 'cpanm', '-L', "$tool-lib");
    $app->cmd(@cmd, './Bead-Test-Twice-1.tar.gz', $url);
    is $app->exit_code, 0, "bead $tool installs it" or diag $app->stdout, $app->stderr;
    my $out = $app->stdout . $app->stderr;
    unlike $out, qr/FAIL|failed/i, "nothing failed" or diag $out;
    ok $dir->child("$tool-lib/lib/perl5/Bead/Test/Twice.pm")->exists, "it's in the lib";
}

# in a project, with an artifact repository that doesn't have its build yet (the installs
# above made one, which a project's `url` to the same file would use)
$app = cli(clean => 1);
system("cp", $dir->child('Bead-Test-Twice-1.tar.gz'), $app->dir) == 0 or die;
$url = "file://" . $app->dir->child('Bead-Test-Twice-1.tar.gz');
$app->write_cpanfile(<<"CF");
requires 'Bead::Test::Twice', url => 'file:Bead-Test-Twice-1.tar.gz';
requires 'Bead::Test::Twice::Other', url => '$url';
CF
$app->cmd($bead, 'install', '-v');
is $app->exit_code, 0, "bead install installs it" or diag $app->stderr;
my @configured = $app->stderr =~ /^(Configuring Bead-Test-Twice-1)/mg;
is scalar(@configured), 1, "configured once" or diag $app->stderr;

done_testing;
