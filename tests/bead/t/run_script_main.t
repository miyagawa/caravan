# bead: `bead run` on a `#!/usr/bin/env -S bead run --script` file runs it as perl's main
# program ($0, caller, DATA and its exit status as `perl FILE` gives them); a block's relative
# urls are next to the script; bead's own -q and -v come before the script.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

sub dist {
    my ($dir, $module, $version) = @_;
    (my $name = $module) =~ s/::/-/g;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    my $root = $dir->child("vendor/$name-1");
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
}

subtest 'a bead-shebang script is the main program' => sub {
    my $app = cli(clean => 1);
    $app->write_file("t1.pl", <<'PL');
#!/usr/bin/env -S bead run --script
package main;
sub run { print "run: $0 @ARGV\n" }
__PACKAGE__->run unless caller;
print scalar <DATA>;
$! = 2;
undef
__END__
data line
PL
    chmod 0755, $app->dir->child("t1.pl");
    $app->cmd($bead, "run", "./t1.pl", "a");
    is $app->exit_code, 0, "a last statement of undef with a stale errno is no failure" or diag $app->stderr;
    is $app->stdout, "run: ./t1.pl a\ndata line\n", "caller is false, and DATA reads after __END__";
    unlike $app->stderr, qr/No such file/;
};

subtest "a block's relative urls are next to the script" => sub {
    my $app = cli(clean => 1);
    for my $d (qw(one two)) {
        my $dir = $app->dir->child($d);
        dist($dir, 'Bead::Test::RelUrl', $d eq 'one' ? '1' : '2');
        $dir->child('app.pl')->spew("=begin cpanfile\n\nrequires 'Bead::Test::RelUrl', url => 'file:vendor/Bead-Test-RelUrl-1';\n\n=end cpanfile\n\n=cut\n\n" . 'use Bead::Test::RelUrl; print "$Bead::Test::RelUrl::VERSION\n";' . "\n");
    }
    $app->cmd($bead, "run", "one/app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "1\n", "the dist next to the script";
    $app->cmd($bead, "run", "two/app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "2\n", "the same block in another directory is another environment";
};

subtest "bead's -q and -v before the script" => sub {
    my $app = cli(clean => 1);
    $app->write_file("s.pl", "=for cpanfile Try::Tiny\n\n=cut\n\n" . 'print "args=@ARGV\n";' . "\n");
    $app->cmd($bead, "run", "-q", "s.pl", "-q", "-v");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "args=-q -v\n", "after the script, they're the script's";
    unlike $app->stderr, qr/Installed|Unrecognized switch/, "-q: the install says nothing";
    $app->cmd($bead, "run", "-v", "--refresh", "s.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "args=\n";
};

done_testing;
