# caravan: one local tarball given twice in a run (as a path and as a file: url, or in two
# cpanfile `url` entries) is built once (PER-192). It was configured twice at the same
# moment, in the same work directory, and both failed.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

my $build = $dir->child('build/Caravan-Test-Twice-1');
$build->child('lib/Caravan/Test/Twice')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Twice", VERSION_FROM => "lib/Caravan/Test/Twice.pm");\n});
$build->child('lib/Caravan/Test/Twice.pm')->spew(qq{package Caravan::Test::Twice;\nour \$VERSION = "1";\n1;\n});
$build->child('lib/Caravan/Test/Twice/Other.pm')->spew(qq{package Caravan::Test::Twice::Other;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-Twice-1.tar.gz'), "Caravan-Test-Twice-1") == 0 or die;
my $url = "file://" . $dir->child('Caravan-Test-Twice-1.tar.gz');

for my $tool (qw(cpm cpanm)) {
    my @cmd = $tool eq 'cpm' ? ($caravan, 'cpm', 'install', '-L', "$tool-lib") : ($caravan, 'cpanm', '-L', "$tool-lib");
    $app->cmd(@cmd, './Caravan-Test-Twice-1.tar.gz', $url);
    is $app->exit_code, 0, "caravan $tool installs it" or diag $app->stdout, $app->stderr;
    my $out = $app->stdout . $app->stderr;
    unlike $out, qr/FAIL|failed/i, "nothing failed" or diag $out;
    ok $dir->child("$tool-lib/lib/perl5/Caravan/Test/Twice.pm")->exists, "it's in the lib";
}

# in a project, with an artifact repository that doesn't have its build yet (the installs
# above made one, which a project's `url` to the same file would use)
$app = cli(clean => 1);
system("cp", $dir->child('Caravan-Test-Twice-1.tar.gz'), $app->dir) == 0 or die;
$url = "file://" . $app->dir->child('Caravan-Test-Twice-1.tar.gz');
$app->write_cpanfile(<<"CF");
requires 'Caravan::Test::Twice', url => 'file:Caravan-Test-Twice-1.tar.gz';
requires 'Caravan::Test::Twice::Other', url => '$url';
CF
$app->run('install', '-v');
is $app->exit_code, 0, "caravan install installs it" or diag $app->stderr;
my @configured = $app->stderr =~ /^(Configuring Caravan-Test-Twice-1)/mg;
is scalar(@configured), 1, "configured once" or diag $app->stderr;

done_testing;
