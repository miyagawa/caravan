# bead: with requires 'perl', the snapshot pins a dual-life module whose core copy on that perl
# is older than a requirement. On a perl whose own core copy is newer, bead install uses core
# in place of the pin, and leaves the snapshot as it is for the older perls.
use strict;
use Digest::SHA ();
use File::Temp ();
use IO::Compress::Gzip qw(gzip $GzipError);
use Module::CoreList ();
use Path::Tiny ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

# Text::Balanced is 1.95 in perl 5.8.1's core, and 2.0.0 or newer in every perl since 5.10
my $core = $Module::CoreList::version{$]}{'Text::Balanced'};
plan skip_all => "this perl's core Text::Balanced isn't newer than 1.97" unless $core && version->parse($core) > version->parse("1.97");

my $src = Path::Tiny->tempdir;
my $pan = Path::Tiny->tempdir;
my $authors = $pan->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
$pan->child('modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n";
for my $v ("1.97", "99.01") {
    my $dir = $src->child("Text-Balanced-$v");
    $dir->child('lib/Text')->mkpath;
    $dir->child('lib/Text/Balanced.pm')->spew("package Text::Balanced;\nour \$VERSION = '$v';\n1;\n");
    $dir->child('Makefile.PL')->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Text::Balanced', VERSION_FROM => 'lib/Text/Balanced.pm');\n");
    system("tar", "czf", $authors->child("Text-Balanced-$v.tar.gz"), "-C", $src, "Text-Balanced-$v") == 0 or die;
}
my $index = sub {
    my ($v) = @_;
    my $t = $text . sprintf("%-40s %s  L/LO/LOCAL/Text-Balanced-%s.tar.gz\n", "Text::Balanced", $v, $v);
    gzip \$t => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
};
my $toml = "[[index]]\nname = \"pan\"\nurl = \"file://$pan\"\ndefault = true\n";
my $digest = sub { my $app = shift; join " ", map Digest::SHA::sha256_hex($app->dir->child($_)->slurp_raw), "cpanfile.snapshot", "cpanfile.snapshot.sha256" };

subtest "a pin older than this perl's core: core is used, the snapshot is kept" => sub {
    $index->("1.97");
    my $app = cli(clean => 1);
    $app->write_file('bead.toml', $toml);
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.96';\n");
    $app->run_ok("install");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Balanced-1\.97$/m, "5.8.1's core is too old: the snapshot pins CPAN's";
    like $app->stdout . $app->stderr, qr/^Using core Text::Balanced \Q$core\E \(perl [\d.]+\) in place of the pinned Text-Balanced-1\.97$/m, "said once" or diag $app->stdout, $app->stderr;
    my $before = $digest->($app);

    $app->run_ok("install");
    is $digest->($app), $before, "bead install again: the snapshot and its .sha256 are unchanged";
    $app->run_ok("install", "--frozen");
    is $digest->($app), $before, "--frozen passes, and changes nothing";
    $app->run_ok("exec", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, $core, "exec loads core's";
    is $app->stderr, "", "and says nothing is missing from the install" or diag $app->stderr;
    $app->run_ok("run", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, $core, "so does run";
    $app->run_ok("list");
    like $app->stdout, qr/^Text::Balanced \(\Q$core\E, core; cpanfile\.snapshot pins Text-Balanced-1\.97\)$/m, "list says which is used";
    $app->run_ok("install", "--local");
    ok !-e $app->dir->child('local/lib/perl5/Text/Balanced.pm'), "--local doesn't copy the pin";
    $app->run_ok("update");
    is $digest->($app), $before, "bead update keeps the pin";
};

subtest "a requirement the floor's core satisfies pins nothing" => sub {
    $index->("1.97");
    my $app = cli();
    $app->write_file('bead.toml', $toml);
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.90';\n");
    $app->run_ok("install");
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Text-Balanced/, "5.8.1's core 1.95 satisfies it";
};

subtest "a requirement no release satisfies on the floor perl" => sub {
    $index->("1.97");
    my $app = cli();
    $app->write_file('bead.toml', $toml);
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '1.98';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "fails, though this perl's core has it";
    like $app->stderr, qr/^  core Text::Balanced \S+, in perl 5\.[\d.]+ and later, satisfies it: raise the cpanfile's requires 'perl' to '5\.\d+'$/m, "says which perl's core would" or diag $app->stderr;
};

subtest "bead lib install of a module this perl's core has newer than CPAN" => sub {
    my %c = %{ $Module::CoreList::version{$]} };
    plan skip_all => "this perl's core lib and Cwd aren't newer than 0.63 and 3.75"
        unless version->parse($c{lib}) > version->parse("0.63") && version->parse($c{Cwd}) > version->parse("3.75");
    my $cpan = Path::Tiny->tempdir;
    $cpan->child('modules')->mkpath;
    my $t = "File: 02packages.details.txt\nLine-Count: 2\n\n"
        . sprintf("%-40s %s  S/SM/SMUELLER/lib-0.63.tar.gz\n", "lib", "0.63")
        . sprintf("%-40s %s  X/XS/XSAWYERX/PathTools-3.75.tar.gz\n", "Cwd", "3.75");
    gzip \$t => $cpan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
    my $app = cli();
    my $lib = Path::Tiny->tempdir;
    $app->run_ok("lib", "install", "-L", "$lib", "--default-index", "file://$cpan", "lib", "Cwd");
    like $app->stderr, qr/^lib is up to date\. \(\Q$c{lib}\E\)$/m, "lib: core's is newer" or diag $app->stderr;
    like $app->stderr, qr/^Cwd is up to date\. \(\Q$c{Cwd}\E\)$/m, "Cwd: core's is newer";
};

subtest "a pin newer than core is installed" => sub {
    $index->("99.01");
    my $app = cli();
    $app->write_file('bead.toml', $toml);
    $app->write_cpanfile("requires 'perl', '5.008001';\nrequires 'Text::Balanced', '99';\n");
    $app->run_ok("install");
    unlike $app->stdout . $app->stderr, qr/Using core/, "no note";
    $app->run_ok("exec", "perl", "-MText::Balanced", "-e", 'print $Text::Balanced::VERSION');
    is $app->stdout, "99.01", "exec loads the pin";
};

done_testing;
