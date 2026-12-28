# caravan: two dists of one install that write the same file (Carton #293: Alt::Crypt::RSA::BigInt
# ships Crypt/RSA.pm, as Crypt-RSA does) are warned about, once per file, naming both and
# whose copy is used; which one wins doesn't depend on which build finished first.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $dir = $app->dir;

# Alt-Caravan-Test-Clash-1 indexes only Alt::Caravan::Test::Clash, but also ships Caravan/Test/Clash.pm
sub dist {
    my ($name, $who, @modules) = @_;
    my $root = $dir->child("build/$name-1");
    my %provides;
    for my $module (@modules) {
        (my $path = "lib/$module.pm") =~ s{::}{/}g;
        $root->child($path)->parent->mkpath;
        $root->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\nour \$WHO = "$who";\n1;\n});
        $provides{$module} = $path;
    }
    my ($main) = @modules;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$main", VERSION => "1");\n});
    my $provides = join ",", map qq("$_":{"file":"$provides{$_}","version":"1"}), $main;
    $root->child('META.json')->spew(qq({"name":"$name","version":"1","meta-spec":{"version":2},"provides":{$provides}}\n));
    system("tar", "-C", $dir->child('build'), "-czf", $dir->child("$name-1.tar.gz"), "$name-1") == 0 or die;
    return $dir->child("$name-1.tar.gz")->stringify;
}
my $alt = dist('Alt-Caravan-Test-Clash', 'alt', 'Alt::Caravan::Test::Clash', 'Caravan::Test::Clash');
my $orig = dist('Caravan-Test-Clash', 'orig', 'Caravan::Test::Clash');

my $warning = qr/^! Caravan\/Test\/Clash\.pm is installed by both (\S+) and (\S+); using (\S+)'s$/m;
sub who { $dir->child(shift, 'lib/perl5/Caravan/Test/Clash.pm')->slurp =~ /WHO = "(\w+)"/ ? $1 : '' }

# caravan lib install: the first target's copy, whichever order the builds finish in
for my $run ([ alt => $alt, $orig ], [ orig => $orig, $alt ]) {
    my ($first, @dists) = @$run;
    for my $n (1 .. 2) {
        my $to = "lib-$first-$n";
        $app->run("lib", "install", "-l", $to, @dists);
        is $app->exit_code, 0 or diag $app->stderr;
        is who($to), $first, "lib install: the first target's copy ($first, run $n)";
        my @w = $app->stderr =~ /$warning/g;
        my $used = $first eq 'alt' ? 'Alt-Caravan-Test-Clash-1' : 'Caravan-Test-Clash-1';
        is $w[2], $used, "... and the warning names it" or diag $app->stderr;
        is_deeply [ sort @w[0, 1] ], [ 'Alt-Caravan-Test-Clash-1', 'Caravan-Test-Clash-1' ], "... with both dists";
        is scalar(() = $app->stderr =~ /installed by both/g), 1, "... once";
        unlike $app->stderr, qr/Alt\/Caravan\/Test\/Clash\.pm|META|packlist|install\.json/, "... and only for the shared file";
    }
}

# --use-install-command: each make install overwrites the one before, so the last one's is used
$app->run("lib", "install", "--use-install-command", "-l", "make-install", $alt, $orig);
is $app->exit_code, 0 or diag $app->stderr;
my @w = $app->stderr =~ /$warning/;
is $w[2], who('make-install') eq 'alt' ? 'Alt-Caravan-Test-Clash-1' : 'Caravan-Test-Clash-1', "--use-install-command names the copy that's in place" or diag $app->stderr;

# caravan cpanm installs each dist as it's built, as cpanm does: the "!" line names the one
# installed last, whose copy is in place
$app->run("cpanm", "-L", "cpanm", $alt, $orig);
is $app->exit_code, 0 or diag $app->stderr;
@w = $app->stderr =~ /$warning/;
is $w[2], who('cpanm') eq 'alt' ? 'Alt-Caravan-Test-Clash-1' : 'Caravan-Test-Clash-1', "cpanm names the copy that's in place" or diag $app->stderr;
is scalar(() = $app->stderr =~ /installed by both/g), 1, "... once";

# the main CLI: caravan exec loads the first dist's copy on @INC, local/ has the same one, and
# a no-op install says nothing again
$dir->child('app')->mkpath;
$dir->child('app/cpanfile')->spew(<<"CPANFILE");
requires 'Alt::Caravan::Test::Clash', url => 'file:../Alt-Caravan-Test-Clash-1.tar.gz';
requires 'Caravan::Test::Clash', url => 'file:../Caravan-Test-Clash-1.tar.gz';
CPANFILE
$app->run_in_dir('app', 'install');
is $app->exit_code, 0 or diag $app->stderr;
@w = $app->stderr =~ /$warning/;
ok @w, "caravan install warns" or diag $app->stderr;
$app->run_in_dir('app', "exec", "perl", "-MCaravan::Test::Clash", "-e", 'print $Caravan::Test::Clash::WHO');
my $exec = $app->stdout;
is $w[2], $exec eq 'alt' ? 'Alt-Caravan-Test-Clash-1' : 'Caravan-Test-Clash-1', "... naming the copy caravan exec loads";
$app->run_in_dir('app', 'install');
unlike $app->stderr, qr/installed by both/, "a no-op install doesn't warn again";
$app->run_in_dir('app', 'install', '--local');
is $app->exit_code, 0 or diag $app->stderr;
is who('app/local'), $exec, "local/ has the copy caravan exec loads";

done_testing;
